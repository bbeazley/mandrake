use std::f32::consts::TAU;

use mandrake_view::billboard::{AtlasFrame, BillboardInstance};

pub const M3_BILLBOARD_FLAG_PREMULT_ADDITIVE: u32 = 1 << 21;

pub const LPGR_FLAG_DECREMENT_TARGET_ON_DEATH: u32 = 0x0000_0001;
pub const LPGR_FLAG_WIND: u32 = 0x0000_0002;
pub const LPGR_FLAG_DIES_BELOW_SURFACE: u32 = 0x0000_0004;
pub const LPGR_FLAG_HAS_LIFESPAN: u32 = 0x0000_0008;
pub const LPGR_FLAG_TRACKS_AGE: u32 = 0x0000_0010;
pub const LPGR_FLAG_STATIC_ANIM: u32 = 0x0000_0020;
pub const LPGR_FLAG_HAS_FADE_IN: u32 = 0x0000_0040;
pub const LPGR_FLAG_HAS_DURATION: u32 = 0x0000_0080;
pub const LPGR_FLAG_HAS_FADE_OUT: u32 = 0x0000_0100;
pub const LPGR_FLAG_FADE_IN_ALPHA: u32 = 0x0000_0200;
pub const LPGR_FLAG_FADE_IN_COUNT: u32 = 0x0000_0400;
pub const LPGR_FLAG_MOVES_WITH_OWNER: u32 = 0x0000_1000;
pub const LPGR_FLAG_FADE_OUT_ALPHA: u32 = 0x0000_2000;
pub const LPGR_FLAG_FADE_OUT_COUNT: u32 = 0x0000_4000;
pub const LPGR_FLAG_FADE_OUT_STOP_SPAWN: u32 = 0x0000_8000;
pub const LPGR_FLAG_DIES_WHEN_EMPTY: u32 = 0x0001_0000;
pub const LPGR_FLAG_HAS_DELAY: u32 = 0x0002_0000;
pub const LPGR_FLAG_FADE_IN_SCALE: u32 = 0x0004_0000;
pub const LPGR_FLAG_FADE_OUT_SCALE: u32 = 0x0008_0000;
pub const LPGR_FLAG_FIXED_BIRTH_ORIGIN: u32 = 0x0010_0000;
pub const LPGR_FLAG_EVEN_ANGLES: u32 = 0x0020_0000;
pub const LPGR_FLAG_SPAWN_ONE_PER_TICK: u32 = 0x0080_0000;
pub const LPGR_FLAG_USE_OWNER_COLOR: u32 = 0x0800_0000;
pub const LPGR_FLAG_IS_MODEL: u32 = 0x1000_0000;
pub const LPGR_FLAG_IS_SPRITE: u32 = 0x4000_0000;
pub const LPGR_FLAG_RADIAL_ROTATION: u32 = 0x8000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LpgrTargetBounds {
    pub origin_fixed: [i32; 3],
    pub radius: i16,
    pub min_z: i16,
    pub max_z: i16,
}

const TELEPORT_THRESHOLD_FIXED: i32 = 4 * 512;

fn be_u16(data: &[u8], off: usize) -> u16 {
    u16::from_be_bytes([data[off], data[off + 1]])
}

fn be_i16(data: &[u8], off: usize) -> i16 {
    i16::from_be_bytes([data[off], data[off + 1]])
}

fn be_u32(data: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn be_i32(data: &[u8], off: usize) -> i32 {
    i32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn be_f32(data: &[u8], off: usize) -> f32 {
    f32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn opt_fourcc(data: &[u8], off: usize) -> Option<[u8; 4]> {
    let b = [data[off], data[off + 1], data[off + 2], data[off + 3]];
    if b == [0, 0, 0, 0] || b == [0xff, 0xff, 0xff, 0xff] {
        None
    } else {
        Some(b)
    }
}

#[derive(Clone, Debug)]
pub struct LocalRng {
    state: u32,
}

impl LocalRng {
    pub fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    pub fn next_u16(&mut self) -> u16 {
        self.state = self
            .state
            .wrapping_mul(0x0019_660d)
            .wrapping_add(0x3c6e_f35f);
        (self.state >> 16) as u16
    }

    pub fn range_i32(&mut self, delta: i32) -> i32 {
        if delta < 1 {
            0
        } else {
            ((i64::from(self.next_u16()) * i64::from(delta)) >> 16) as i32
        }
    }

    pub fn range_i16(&mut self, delta: i16) -> i16 {
        if delta < 1 {
            0
        } else {
            ((i32::from(delta) * i32::from(self.next_u16())) >> 16) as i16
        }
    }

    pub fn range_u16(&mut self, delta: u16) -> u16 {
        if delta == 0 {
            0
        } else {
            ((u32::from(delta) * u32::from(self.next_u16())) >> 16) as u16
        }
    }
}

fn trig_q14(angle: u16) -> (i32, i32) {
    let idx = angle.wrapping_add(0x20) >> 6;
    let rad = (f64::from(idx) / 1024.0) * std::f64::consts::TAU;
    let c = (rad.cos() * 16384.0).round() as i32;
    let s = (rad.sin() * 16384.0).round() as i32;
    (c, s)
}

fn mul_q14(val: i32, trig: i32) -> i32 {
    ((i64::from(val) * i64::from(trig)) >> 14) as i32
}

fn rotate_xy_q16(vx: i32, vy: i32, facing: u16) -> (i32, i32) {
    let x = (vx >> 8) as i16 as f64;
    let y = (vy >> 8) as i16 as f64;
    let r = (x * x + y * y).sqrt();
    let base_ang = (y.atan2(x) / std::f64::consts::TAU * 65536.0).round() as i32;
    let ang = (facing as i32).wrapping_add(base_ang) as u16;
    let (c, s) = trig_q14(ang);
    let rx = (mul_q14(r.round() as i32, c)) << 8;
    let ry = (mul_q14(r.round() as i32, s)) << 8;
    (rx, ry)
}

fn rotate_offset_xy(ox: i32, oy: i32, facing: u16) -> (i32, i32) {
    let x = f64::from(ox);
    let y = f64::from(oy);
    let r = (x * x + y * y).sqrt().round() as i32;
    let base_ang = (y.atan2(x) / std::f64::consts::TAU * 65536.0).round() as i32;
    let ang = (facing as i32).wrapping_add(base_ang) as u16;
    let (c, s) = trig_q14(ang);
    (mul_q14(r, c), mul_q14(r, s))
}

#[derive(Clone, Copy, Debug)]
pub struct LpgrDef {
    pub flags: u32,
    pub sprite_tag: Option<[u8; 4]>,
    pub physics_tag: Option<[u8; 4]>,
    pub scale_base: i16,
    pub scale_delta: i16,
    pub target_count_base: i16,
    pub target_count_delta: i16,
    pub initial_radius_base: i32,
    pub initial_radius_delta: i32,
    pub lifespan_base: i32,
    pub lifespan_delta: i32,
    pub z_offset: i16,
    pub fade_in_base: i16,
    pub fade_in_delta: i16,
    pub fade_out_base: i16,
    pub fade_out_delta: i16,
    pub duration_base: i32,
    pub duration_delta: i32,
    pub z_vel: i16,
    pub z_accel: i16,
    pub delay_base: i16,
    pub delay_delta: i16,
    pub next_lpgr_tag: Option<[u8; 4]>,
    pub local_light_tag: Option<[u8; 4]>,
}

impl LpgrDef {
    pub const SIZE: usize = 128;

    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        if data.len() < Self::SIZE {
            return None;
        }
        Some(Self {
            flags: be_u32(data, 0x00),
            sprite_tag: opt_fourcc(data, 0x04),
            physics_tag: opt_fourcc(data, 0x08),
            scale_base: be_i16(data, 0x10),
            scale_delta: be_i16(data, 0x12),
            target_count_base: be_i16(data, 0x18),
            target_count_delta: be_i16(data, 0x1a),
            initial_radius_base: be_i32(data, 0x1c),
            initial_radius_delta: be_i32(data, 0x20),
            lifespan_base: be_i32(data, 0x24),
            lifespan_delta: be_i32(data, 0x28),
            z_offset: be_i16(data, 0x2e),
            fade_in_base: be_i16(data, 0x30),
            fade_in_delta: be_i16(data, 0x32),
            fade_out_base: be_i16(data, 0x34),
            fade_out_delta: be_i16(data, 0x36),
            duration_base: be_i32(data, 0x38),
            duration_delta: be_i32(data, 0x3c),
            z_vel: be_i16(data, 0x40),
            z_accel: be_i16(data, 0x42),
            delay_base: be_i16(data, 0x44),
            delay_delta: be_i16(data, 0x46),
            next_lpgr_tag: opt_fourcc(data, 0x50),
            local_light_tag: opt_fourcc(data, 0x54),
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub enum PhysDef {
    Linear {
        flags: u32,
        accel: [i32; 3],
        vel: [i32; 3],
        vel_delta: [i32; 3],
        accel_delta: [i32; 3],
    },
    Spiral {
        flags: u32,
        ang_accel: u16,
        ang_vel_base: u16,
        ang_vel_delta: u16,
        z_amp_max: i16,
        z_freq: i32,
        radial_vel: i32,
        z_accel: i32,
    },
    Cylindrical {
        flags: u32,
        yaw_vel_base: u16,
        yaw_vel_delta: u16,
        freq: i32,
    },
    PointAttractor {
        flags: u32,
        max_vel: i32,
        accel: i32,
        z_off: i16,
    },
    Converging {
        flags: u32,
        yaw_vel_base: u16,
        yaw_vel_delta: u16,
        pitch_base: u16,
        pitch_delta: u16,
    },
    ExplosiveGas {
        flags: u32,
        vel_base: i32,
        vel_delta: i32,
        radial_accel: i32,
        accel: [i32; 3],
        drag: i16,
    },
}

impl PhysDef {
    pub const SIZE: usize = 64;

    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        if data.len() < 0x38 {
            return None;
        }
        let phys_type = be_u16(data, 0x00);
        let flags = be_u32(data, 0x04);
        match phys_type {
            0 => Some(Self::Linear {
                flags,
                accel: [be_i32(data, 0x08), be_i32(data, 0x0c), be_i32(data, 0x10)],
                vel: [be_i32(data, 0x14), be_i32(data, 0x18), be_i32(data, 0x1c)],
                vel_delta: [be_i32(data, 0x20), be_i32(data, 0x24), be_i32(data, 0x28)],
                accel_delta: [be_i32(data, 0x2c), be_i32(data, 0x30), be_i32(data, 0x34)],
            }),
            1 => Some(Self::Spiral {
                flags,
                ang_accel: be_u16(data, 0x08),
                ang_vel_base: be_u16(data, 0x0a),
                ang_vel_delta: be_u16(data, 0x0c),
                z_amp_max: be_i16(data, 0x0e),
                z_freq: be_i32(data, 0x10),
                radial_vel: be_i32(data, 0x14),
                z_accel: be_i32(data, 0x18),
            }),
            2 => Some(Self::Cylindrical {
                flags,
                yaw_vel_base: be_u16(data, 0x08),
                yaw_vel_delta: be_u16(data, 0x0a),
                freq: be_i32(data, 0x0c),
            }),
            3 => Some(Self::PointAttractor {
                flags,
                max_vel: be_i32(data, 0x08),
                accel: be_i32(data, 0x10),
                z_off: be_i16(data, 0x14),
            }),
            4 => Some(Self::Converging {
                flags,
                yaw_vel_base: be_u16(data, 0x08),
                yaw_vel_delta: be_u16(data, 0x0a),
                pitch_base: be_u16(data, 0x0c),
                pitch_delta: be_u16(data, 0x0e),
            }),
            5 => Some(Self::ExplosiveGas {
                flags,
                vel_base: be_i32(data, 0x08),
                vel_delta: be_i32(data, 0x0c),
                radial_accel: be_i32(data, 0x10),
                accel: [be_i32(data, 0x14), be_i32(data, 0x18), be_i32(data, 0x1c)],
                drag: be_i16(data, 0x20),
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SpriLayerDef {
    pub base_size: [f32; 2],
    pub anchor: [f32; 2],
    pub texture_stack: Option<[u8; 4]>,
    pub stack_index: u32,
    pub texture_index: u32,
}

#[derive(Clone, Debug)]
pub struct SpriAnimDef {
    pub weight: u32,
    pub loop_count: i32,
    pub flags: u32,
    pub layer_indices: Vec<usize>,
    pub durations: Vec<i32>,
    pub colors: Vec<[f32; 4]>,
    pub rotations_rad: Vec<f32>,
    pub scales: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct SpriDef {
    pub layers: Vec<SpriLayerDef>,
    pub anims: Vec<SpriAnimDef>,
    pub total_weight: u32,
}

impl SpriDef {
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        if data.len() < 0x1c {
            return None;
        }
        let layer_count = be_u32(data, 0) as usize;
        let anim_count = be_u32(data, 4) as usize;
        let layers_end = 0x1cusize.checked_add(layer_count.checked_mul(0x80)?)?;
        if layers_end > data.len() {
            return None;
        }
        let mut layers = Vec::with_capacity(layer_count);
        for i in 0..layer_count {
            let b = 0x1c + i * 0x80;
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            for v in 0..4 {
                let x = be_f32(data, b + v * 8);
                let y = be_f32(data, b + v * 8 + 4);
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
            let w = (max_x - min_x).abs();
            let h = (max_y - min_y).abs();
            let ax = if w > 1e-6 { -min_x / w } else { 0.5 };
            let ay = if h > 1e-6 { 1.0 - (-min_y / h) } else { 0.5 };
            layers.push(SpriLayerDef {
                base_size: [w, h],
                anchor: [ax, ay],
                texture_stack: opt_fourcc(data, b + 0x60),
                stack_index: be_u32(data, b + 0x64),
                texture_index: be_u32(data, b + 0x68),
            });
        }

        let anim_headers_end = layers_end.checked_add(anim_count.checked_mul(40)?)?;
        if anim_headers_end > data.len() {
            return None;
        }
        let mut anim_meta = Vec::with_capacity(anim_count);
        let mut total_kf = 0usize;
        for i in 0..anim_count {
            let b = layers_end + i * 40;
            let nkf = be_u32(data, b) as usize;
            let weight = be_u32(data, b + 4);
            let loop_count = be_i32(data, b + 8);
            let flags = be_u32(data, b + 12);
            total_kf = total_kf.checked_add(nkf)?;
            anim_meta.push((nkf, weight, loop_count, flags));
        }
        let kf_end = anim_headers_end.checked_add(total_kf.checked_mul(36)?)?;
        if kf_end > data.len() {
            return None;
        }

        let mut anims = Vec::with_capacity(anim_count);
        let mut total_weight = 0u32;
        let mut pos = anim_headers_end;
        for (nkf, weight, loop_count, flags) in anim_meta {
            let layer_indices = (0..nkf)
                .map(|i| be_u32(data, pos + i * 4) as usize)
                .collect();
            let dur_off = pos + nkf * 4;
            let durations = (0..nkf).map(|i| be_i32(data, dur_off + i * 4)).collect();
            let col_off = dur_off + nkf * 4;
            let colors = (0..nkf)
                .map(|i| {
                    [
                        be_f32(data, col_off + i * 16).clamp(0.0, 1.0),
                        be_f32(data, col_off + i * 16 + 4).clamp(0.0, 1.0),
                        be_f32(data, col_off + i * 16 + 8).clamp(0.0, 1.0),
                        be_f32(data, col_off + i * 16 + 12).clamp(0.0, 1.0),
                    ]
                })
                .collect();
            let rot_off = col_off + nkf * 16;
            let rotations_rad = (0..nkf)
                .map(|i| be_f32(data, rot_off + i * 4).to_radians())
                .collect();
            let scale_off = rot_off + nkf * 8;
            let scales = (0..nkf).map(|i| be_f32(data, scale_off + i * 4)).collect();
            pos += nkf * 36;
            total_weight = total_weight.saturating_add(weight);
            anims.push(SpriAnimDef {
                weight,
                loop_count,
                flags,
                layer_indices,
                durations,
                colors,
                rotations_rad,
                scales,
            });
        }

        Some(Self {
            layers,
            anims,
            total_weight,
        })
    }
}

#[derive(Clone, Copy, Debug)]
enum ParticlePhysState {
    None,
    Linear {
        vel: [i32; 3],
    },
    Spiral {
        angle: u16,
        ang_vel: u16,
        radius: i32,
        z_amp: i32,
        period: i32,
        phase: i32,
        z_vel: i32,
    },
    Cylindrical {
        yaw: u16,
        yaw_vel: u16,
        pitch: u16,
        pitch_vel: u16,
        radius: i32,
        period: i32,
        phase: i32,
    },
    PointAttractor {
        vel: [i32; 2],
    },
    Converging {
        yaw: u16,
        yaw_vel: u16,
        pitch: u16,
        pitch_vel: u16,
        radius: i32,
        total_ticks: i32,
        elapsed: i32,
    },
    ExplosiveGas {
        vel: [i32; 3],
        acc: [i32; 3],
    },
}

#[derive(Clone, Debug)]
pub struct LpgrParticle {
    pub origin_fixed: [i32; 3],
    pub offset_fixed: [i32; 3],
    pub prev_world_fixed: [i32; 3],
    pub scale_q8: i16,
    pub age_ticks: i32,
    pub elapsed_ticks: i32,
    pub lifespan_ticks: i32,
    pub anim_idx: usize,
    pub kf_idx: usize,
    pub kf_ticks_left: i32,
    pub anim_loops_left: i32,
    pub birth_index: u32,
    pub seed: u32,
    phys_state: ParticlePhysState,
}

impl LpgrParticle {
    pub fn world_fixed(&self) -> [i32; 3] {
        [
            self.origin_fixed[0].wrapping_add(self.offset_fixed[0]),
            self.origin_fixed[1].wrapping_add(self.offset_fixed[1]),
            self.origin_fixed[2].wrapping_add(self.offset_fixed[2]),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LpgrGroupState {
    FadeIn,
    Active,
    FadeOut,
    Dead,
}

#[derive(Clone, Debug)]
pub struct LpgrGroup {
    pub def: LpgrDef,
    pub phys: Option<PhysDef>,
    pub origin_fixed: [i32; 3],
    pub target_bounds: Option<LpgrTargetBounds>,
    pub z_offset_accum: i32,
    pub z_vel_accum: i32,
    pub facing: u16,
    pub owner_color: [f32; 3],
    pub state: LpgrGroupState,
    pub state_ticks: i32,
    pub delay_ticks: i32,
    pub fade_in_ticks: i32,
    pub fade_out_ticks: i32,
    pub duration_ticks: i32,
    pub target_count: i32,
    pub initial_target_count: i32,
    pub total_ticks: i32,
    pub group_fade: f32,
    pub scale_override: Option<i16>,
    pub particles: Vec<LpgrParticle>,
    pub extinguished: bool,
    base_seed: u32,
    next_particle_id: u32,
    rng: LocalRng,
}

impl LpgrGroup {
    pub fn new(
        def: LpgrDef,
        phys: Option<PhysDef>,
        spri: Option<&SpriDef>,
        origin_fixed: [i32; 3],
        facing: u16,
        owner_color: Option<[u8; 3]>,
        seed: u32,
    ) -> Self {
        Self::new_with_target_bounds(
            def,
            phys,
            spri,
            origin_fixed,
            facing,
            owner_color,
            seed,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_target_bounds(
        def: LpgrDef,
        phys: Option<PhysDef>,
        spri: Option<&SpriDef>,
        origin_fixed: [i32; 3],
        facing: u16,
        owner_color: Option<[u8; 3]>,
        seed: u32,
        target_bounds: Option<LpgrTargetBounds>,
    ) -> Self {
        let mut rng = LocalRng::new(seed);
        let z_off = i32::from(def.z_offset);
        let init_origin = [origin_fixed[0], origin_fixed[1], origin_fixed[2] + z_off];
        let _group_scale = def.scale_base.wrapping_add(rng.range_i16(def.scale_delta));
        let target_count = i32::from(
            def.target_count_base
                .wrapping_add(rng.range_i16(def.target_count_delta)),
        )
        .max(0);
        let mut fade_in_ticks = 0;
        let mut delay_ticks = 0;
        if (def.flags & LPGR_FLAG_HAS_FADE_IN) != 0 {
            fade_in_ticks = i32::from(
                def.fade_in_base
                    .wrapping_add(rng.range_i16(def.fade_in_delta)),
            );
            if (def.flags & LPGR_FLAG_HAS_DELAY) != 0 {
                delay_ticks =
                    i32::from(def.delay_base.wrapping_add(rng.range_i16(def.delay_delta)));
            }
        }
        let duration_ticks = if (def.flags & LPGR_FLAG_HAS_DURATION) != 0 {
            def.duration_base
                .wrapping_add(rng.range_i32(def.duration_delta))
        } else {
            0
        };
        let fade_out_ticks = if (def.flags & LPGR_FLAG_HAS_FADE_OUT) != 0 {
            i32::from(
                def.fade_out_base
                    .wrapping_add(rng.range_i16(def.fade_out_delta)),
            )
        } else {
            0
        };
        let owner_rgb = if (def.flags & LPGR_FLAG_USE_OWNER_COLOR) != 0 {
            match owner_color {
                Some([r, g, b]) => [
                    f32::from(r) / 255.0,
                    f32::from(g) / 255.0,
                    f32::from(b) / 255.0,
                ],
                None => [1.0, 1.0, 1.0],
            }
        } else {
            [1.0, 1.0, 1.0]
        };

        let initial_state = if (def.flags & LPGR_FLAG_HAS_FADE_IN) != 0 {
            LpgrGroupState::FadeIn
        } else {
            LpgrGroupState::Active
        };

        let mut group = Self {
            def,
            phys,
            origin_fixed: init_origin,
            target_bounds,
            z_offset_accum: z_off,
            z_vel_accum: i32::from(def.z_vel),
            facing,
            owner_color: owner_rgb,
            state: initial_state,
            state_ticks: 0,
            delay_ticks,
            fade_in_ticks,
            fade_out_ticks,
            duration_ticks,
            target_count,
            initial_target_count: target_count,
            total_ticks: 0,
            group_fade: 1.0,
            scale_override: None,
            particles: Vec::with_capacity(target_count.min(64) as usize),
            extinguished: false,
            base_seed: seed,
            next_particle_id: 0,
            rng,
        };

        if (group.def.flags & LPGR_FLAG_HAS_FADE_IN) == 0 {
            group.maintain_target_count(spri, group.target_count);
        }
        group
    }

    pub fn prewarm<F>(&mut self, spri: Option<&SpriDef>, mut surface_z_at: F, ticks: u32)
    where
        F: FnMut(i32, i32) -> i32,
    {
        for _ in 0..ticks {
            if self.state == LpgrGroupState::Dead {
                break;
            }
            self.step_tick(spri, &mut surface_z_at);
        }
    }

    pub fn move_origin(&mut self, base_origin_fixed: [i32; 3], facing: u16) {
        self.facing = facing;
        let new_origin = [
            base_origin_fixed[0],
            base_origin_fixed[1],
            base_origin_fixed[2] + self.z_offset_accum,
        ];
        let dx = new_origin[0].wrapping_sub(self.origin_fixed[0]);
        let dy = new_origin[1].wrapping_sub(self.origin_fixed[1]);
        let dz = new_origin[2].wrapping_sub(self.origin_fixed[2]);
        if dx == 0 && dy == 0 && dz == 0 {
            return;
        }
        let teleported = dx.abs() > TELEPORT_THRESHOLD_FIXED
            || dy.abs() > TELEPORT_THRESHOLD_FIXED
            || dz.abs() > TELEPORT_THRESHOLD_FIXED;
        let moves_with = (self.def.flags & LPGR_FLAG_MOVES_WITH_OWNER) != 0;
        let fixed_birth = (self.def.flags & LPGR_FLAG_FIXED_BIRTH_ORIGIN) != 0;

        if teleported {
            for p in &mut self.particles {
                p.origin_fixed = new_origin;
                p.prev_world_fixed = p.world_fixed();
            }
        } else if !moves_with {
            if !fixed_birth {
                for p in &mut self.particles {
                    p.offset_fixed[0] = p.offset_fixed[0].wrapping_sub(dx);
                    p.offset_fixed[1] = p.offset_fixed[1].wrapping_sub(dy);
                    p.offset_fixed[2] = p.offset_fixed[2].wrapping_sub(dz);
                    p.origin_fixed = new_origin;
                }
            }
        } else if !fixed_birth {
            for p in &mut self.particles {
                p.origin_fixed = new_origin;
            }
        } else {
            for p in &mut self.particles {
                p.offset_fixed[0] = p.offset_fixed[0].wrapping_add(dx);
                p.offset_fixed[1] = p.offset_fixed[1].wrapping_add(dy);
                p.offset_fixed[2] = p.offset_fixed[2].wrapping_add(dz);
            }
        }
        self.origin_fixed = new_origin;
    }

    pub fn backproject_initial_prev_origin(&mut self, prev_base_origin_fixed: [i32; 3]) {
        if (self.def.flags & LPGR_FLAG_MOVES_WITH_OWNER) == 0 {
            return;
        }
        let prev_origin = [
            prev_base_origin_fixed[0],
            prev_base_origin_fixed[1],
            prev_base_origin_fixed[2] + self.z_offset_accum,
        ];
        let dx = self.origin_fixed[0].wrapping_sub(prev_origin[0]);
        let dy = self.origin_fixed[1].wrapping_sub(prev_origin[1]);
        let dz = self.origin_fixed[2].wrapping_sub(prev_origin[2]);
        if (dx == 0 && dy == 0 && dz == 0)
            || dx.abs() > TELEPORT_THRESHOLD_FIXED
            || dy.abs() > TELEPORT_THRESHOLD_FIXED
            || dz.abs() > TELEPORT_THRESHOLD_FIXED
        {
            return;
        }
        for p in &mut self.particles {
            p.prev_world_fixed[0] = p.prev_world_fixed[0].wrapping_sub(dx);
            p.prev_world_fixed[1] = p.prev_world_fixed[1].wrapping_sub(dy);
            p.prev_world_fixed[2] = p.prev_world_fixed[2].wrapping_sub(dz);
        }
    }

    pub fn begin_fade_out(&mut self) {
        if self.state != LpgrGroupState::Dead && self.state != LpgrGroupState::FadeOut {
            self.state = LpgrGroupState::FadeOut;
            self.state_ticks = 0;
        }
    }

    pub fn advance_tick_with_origin<F>(
        &mut self,
        base_origin_fixed: [i32; 3],
        facing: u16,
        spri: Option<&SpriDef>,
        surface_z_at: F,
    ) where
        F: FnMut(i32, i32) -> i32,
    {
        if self.state == LpgrGroupState::Dead {
            return;
        }
        let old_origin = self.origin_fixed;
        for p in &mut self.particles {
            p.prev_world_fixed = p.world_fixed();
        }
        self.move_origin(base_origin_fixed, facing);
        let spawn_prev_shift = if (self.def.flags & LPGR_FLAG_MOVES_WITH_OWNER) != 0 {
            let dx = self.origin_fixed[0].wrapping_sub(old_origin[0]);
            let dy = self.origin_fixed[1].wrapping_sub(old_origin[1]);
            let dz = self.origin_fixed[2].wrapping_sub(old_origin[2]);
            let moved = dx != 0 || dy != 0 || dz != 0;
            let teleported = dx.abs() > TELEPORT_THRESHOLD_FIXED
                || dy.abs() > TELEPORT_THRESHOLD_FIXED
                || dz.abs() > TELEPORT_THRESHOLD_FIXED;
            (moved && !teleported).then_some([dx, dy, dz])
        } else {
            None
        };
        self.step_tick_inner(spri, surface_z_at, spawn_prev_shift);
    }

    pub fn step_tick<F>(&mut self, spri: Option<&SpriDef>, surface_z_at: F)
    where
        F: FnMut(i32, i32) -> i32,
    {
        if self.state == LpgrGroupState::Dead {
            return;
        }
        for p in &mut self.particles {
            p.prev_world_fixed = p.world_fixed();
        }
        self.step_tick_inner(spri, surface_z_at, None);
    }

    fn step_tick_inner<F>(
        &mut self,
        spri: Option<&SpriDef>,
        mut surface_z_at: F,
        spawn_prev_shift: Option<[i32; 3]>,
    ) where
        F: FnMut(i32, i32) -> i32,
    {
        self.total_ticks = self.total_ticks.saturating_add(1);

        let z_accel = i32::from(self.def.z_accel);
        if self.z_vel_accum != 0 || z_accel != 0 {
            let dz = z_accel + self.z_vel_accum;
            self.z_offset_accum += dz;
            self.z_vel_accum += z_accel;
            self.origin_fixed[2] += dz;
        }

        let mut eff_target = self.target_count;
        let mut fade_atten = 0.0f32;
        self.scale_override = None;

        match self.state {
            LpgrGroupState::FadeIn => {
                self.state_ticks += 1;
                if (self.def.flags & LPGR_FLAG_HAS_FADE_IN) != 0
                    && self.state_ticks < self.delay_ticks + self.fade_in_ticks
                {
                    let frac = if self.state_ticks > self.delay_ticks && self.fade_in_ticks > 0 {
                        ((self.state_ticks - self.delay_ticks) * 0x10000) / self.fade_in_ticks
                    } else {
                        0
                    };
                    if (self.def.flags & LPGR_FLAG_FADE_IN_ALPHA) != 0 {
                        fade_atten = (0xffff - frac).clamp(0, 0xffff) as f32 / 65535.0;
                    }
                    if (self.def.flags & LPGR_FLAG_FADE_IN_COUNT) != 0 {
                        eff_target = (self.target_count * frac) >> 16;
                    }
                    if (self.def.flags & LPGR_FLAG_FADE_IN_SCALE) != 0 {
                        self.scale_override = Some((frac >> 8) as i16);
                    }
                } else {
                    self.state = LpgrGroupState::Active;
                    self.state_ticks = 0;
                }
            }
            LpgrGroupState::Active => {
                if (self.def.flags & LPGR_FLAG_HAS_DURATION) != 0 {
                    self.duration_ticks -= 1;
                    if self.duration_ticks < 0 {
                        self.state = LpgrGroupState::FadeOut;
                        self.state_ticks = 0;
                    }
                } else if (self.def.flags & LPGR_FLAG_DIES_WHEN_EMPTY) != 0
                    && self.particles.is_empty()
                {
                    self.state = LpgrGroupState::FadeOut;
                    self.state_ticks = 0;
                }
            }
            LpgrGroupState::FadeOut => {
                self.state_ticks += 1;
                if (self.def.flags & LPGR_FLAG_HAS_FADE_OUT) == 0 {
                    self.extinguished = true;
                    self.state = LpgrGroupState::Dead;
                    self.particles.clear();
                    return;
                }
                let empty_dead =
                    (self.def.flags & LPGR_FLAG_DIES_WHEN_EMPTY) != 0 && self.particles.is_empty();
                if empty_dead
                    || (self.fade_out_ticks > 0 && self.state_ticks >= self.fade_out_ticks)
                {
                    self.extinguished = true;
                    self.state = LpgrGroupState::Dead;
                    self.particles.clear();
                    return;
                }
                let frac = if self.fade_out_ticks > 0 {
                    ((i64::from(self.state_ticks) << 16) / i64::from(self.fade_out_ticks)) as i32
                } else {
                    0
                };
                if (self.def.flags & LPGR_FLAG_FADE_OUT_ALPHA) != 0 {
                    fade_atten = (frac & 0xffff) as f32 / 65535.0;
                }
                if (self.def.flags & LPGR_FLAG_FADE_OUT_STOP_SPAWN) != 0 {
                    eff_target = 0;
                } else if (self.def.flags & LPGR_FLAG_FADE_OUT_COUNT) != 0 {
                    eff_target = ((i64::from(self.target_count) * i64::from(frac)) >> 16) as i32;
                }
                if (self.def.flags & LPGR_FLAG_FADE_OUT_SCALE) != 0 {
                    self.scale_override = Some(((0x10000i32.wrapping_sub(frac)) >> 8) as i16);
                }
            }
            LpgrGroupState::Dead => return,
        }

        self.group_fade = (1.0 - fade_atten).clamp(0.0, 1.0);

        let pre_spawn_len = self.particles.len();
        self.maintain_target_count(spri, eff_target);
        if let Some([dx, dy, dz]) = spawn_prev_shift {
            for p in &mut self.particles[pre_spawn_len..] {
                p.prev_world_fixed[0] = p.prev_world_fixed[0].wrapping_sub(dx);
                p.prev_world_fixed[1] = p.prev_world_fixed[1].wrapping_sub(dy);
                p.prev_world_fixed[2] = p.prev_world_fixed[2].wrapping_sub(dz);
            }
        }

        let flags = self.def.flags;
        let phys = self.phys;
        let facing = self.facing;
        let mut i = 0usize;
        while i < self.particles.len() {
            let alive = Self::step_particle(
                &mut self.particles[i],
                &mut self.rng,
                flags,
                phys,
                facing,
                spri,
                &mut surface_z_at,
            );
            if alive {
                i += 1;
            } else {
                self.particles.swap_remove(i);
                if (flags & LPGR_FLAG_DECREMENT_TARGET_ON_DEATH) != 0 {
                    self.target_count = self.target_count.saturating_sub(1).max(0);
                }
            }
        }

        if (flags & LPGR_FLAG_DIES_WHEN_EMPTY) != 0
            && (flags & LPGR_FLAG_DIES_BELOW_SURFACE) != 0
            && self.particles.is_empty()
            && self.origin_fixed[2] < surface_z_at(self.origin_fixed[0], self.origin_fixed[1])
        {
            self.extinguished = true;
            self.state = LpgrGroupState::Dead;
        }
    }

    fn maintain_target_count(&mut self, spri: Option<&SpriDef>, desired: i32) {
        let cur = i32::try_from(self.particles.len()).unwrap_or(i32::MAX);
        if cur >= desired {
            return;
        }
        let mut to_spawn = desired.saturating_sub(cur).min(4096);
        if (self.def.flags & LPGR_FLAG_SPAWN_ONE_PER_TICK) != 0 && to_spawn > 1 {
            to_spawn = 1;
        }
        for s in 0..to_spawn {
            let even_angle = if (self.def.flags & LPGR_FLAG_EVEN_ANGLES) != 0 && to_spawn > 0 {
                Some(((i64::from(s) << 16) / i64::from(to_spawn)) as u16)
            } else {
                None
            };
            let p = self.spawn_particle(spri, even_angle);
            self.particles.push(p);
        }
    }

    fn spawn_particle(&mut self, spri: Option<&SpriDef>, even_angle: Option<u16>) -> LpgrParticle {
        let r = self
            .def
            .initial_radius_base
            .wrapping_add(self.rng.range_i32(self.def.initial_radius_delta));

        let (offset_fixed, phys_state) = match self.phys {
            None => {
                let ang = even_angle.unwrap_or_else(|| self.rng.next_u16());
                let (c, s) = trig_q14(ang);
                ([mul_q14(r, c), mul_q14(r, s), 0], ParticlePhysState::None)
            }
            Some(PhysDef::Linear {
                flags,
                vel,
                vel_delta,
                ..
            }) => {
                let ang = self.rng.next_u16();
                let mut vx = ((vel[0] >> 8) + self.rng.range_i32(vel_delta[0] >> 8)) << 8;
                let mut vy = ((vel[1] >> 8) + self.rng.range_i32(vel_delta[1] >> 8)) << 8;
                let vz = ((vel[2] >> 8) + self.rng.range_i32(vel_delta[2] >> 8)) << 8;
                if (flags & 2) != 0 {
                    let (rx, ry) = rotate_xy_q16(vx, vy, self.facing);
                    vx = rx;
                    vy = ry;
                }
                let (c, s) = trig_q14(ang);
                let (mut ox, mut oy, oz) = if (flags & 1) != 0
                    && let Some(tb) = self.target_bounds
                    && tb.radius >= 0
                {
                    let z_span = i32::from(tb.max_z) - i32::from(tb.min_z);
                    let z_rand = if z_span > 0 {
                        self.rng.range_i32(z_span)
                    } else {
                        0
                    };
                    (
                        tb.origin_fixed[0]
                            .wrapping_sub(self.origin_fixed[0])
                            .wrapping_add(mul_q14(i32::from(tb.radius), c)),
                        tb.origin_fixed[1]
                            .wrapping_sub(self.origin_fixed[1])
                            .wrapping_add(mul_q14(i32::from(tb.radius), s)),
                        tb.origin_fixed[2]
                            .wrapping_sub(self.origin_fixed[2])
                            .wrapping_add(i32::from(tb.min_z))
                            .wrapping_add(z_rand),
                    )
                } else {
                    (mul_q14(r, c), mul_q14(r, s), 0)
                };
                if (flags & 2) != 0 {
                    let (rx, ry) = rotate_offset_xy(ox, oy, self.facing);
                    ox = rx;
                    oy = ry;
                }
                (
                    [ox, oy, oz],
                    ParticlePhysState::Linear { vel: [vx, vy, vz] },
                )
            }
            Some(PhysDef::Spiral {
                ang_vel_base,
                ang_vel_delta,
                z_amp_max,
                z_freq,
                ..
            }) => {
                let phase_rand = self.rng.next_u16();
                let angle = even_angle.unwrap_or_else(|| self.rng.next_u16());
                let ang_vel = ang_vel_base.wrapping_add(self.rng.range_u16(ang_vel_delta));
                let (period, phase) = if z_freq == 0 {
                    (0x10000, 0)
                } else {
                    (
                        (0x10000i64 / i64::from(z_freq)) as i32,
                        (i32::from(phase_rand)) / z_freq,
                    )
                };
                let z_max = i32::from(z_amp_max);
                let z_amp = if z_max * 2 < 1 {
                    -z_max
                } else {
                    self.rng.range_i32(z_max * 2) - z_max
                };
                let (c, s) = trig_q14(angle);
                let (zc, _) = trig_q14(phase_rand);
                let ox = mul_q14(r, c);
                let oy = mul_q14(r, s);
                let oz = mul_q14(z_amp, zc);
                (
                    [ox, oy, oz],
                    ParticlePhysState::Spiral {
                        angle,
                        ang_vel,
                        radius: r,
                        z_amp,
                        period: period.max(1),
                        phase,
                        z_vel: 0,
                    },
                )
            }
            Some(PhysDef::Cylindrical {
                flags,
                yaw_vel_base,
                yaw_vel_delta,
                freq,
            }) => {
                let phase_rand = if (flags & 1) != 0 {
                    self.rng.next_u16()
                } else {
                    0
                };
                let yaw = self.rng.next_u16();
                let yaw_vel = yaw_vel_base.wrapping_add(self.rng.range_u16(yaw_vel_delta));
                let pitch = self.rng.next_u16();
                let (period, phase) = if freq == 0 {
                    (0x10000, 0)
                } else {
                    (
                        (0x10000i64 / i64::from(freq)) as i32,
                        i32::from(phase_rand) / freq,
                    )
                };
                let (fc, _) = trig_q14(phase_rand);
                let (pc, ps) = trig_q14(pitch);
                let (yc, ys) = trig_q14(yaw);
                let r_eff = mul_q14(r, fc);
                let xy = mul_q14(r_eff, pc);
                let ox = mul_q14(xy, yc);
                let oy = mul_q14(xy, ys);
                let oz = mul_q14(r_eff, ps);
                (
                    [ox, oy, oz],
                    ParticlePhysState::Cylindrical {
                        yaw,
                        yaw_vel,
                        pitch,
                        pitch_vel: 0,
                        radius: r,
                        period: period.max(1),
                        phase,
                    },
                )
            }
            Some(PhysDef::PointAttractor { .. }) => {
                let ang = self.rng.next_u16();
                let (c, s) = trig_q14(ang);
                (
                    [mul_q14(r, c), mul_q14(r, s), 0],
                    ParticlePhysState::PointAttractor { vel: [0, 0] },
                )
            }
            Some(PhysDef::Converging {
                yaw_vel_base,
                yaw_vel_delta,
                pitch_base,
                pitch_delta,
                ..
            }) => {
                let yaw = self.rng.next_u16();
                let yaw_vel = yaw_vel_base.wrapping_add(self.rng.range_u16(yaw_vel_delta));
                let pitch = pitch_base.wrapping_add(self.rng.range_u16(pitch_delta));
                let total_ticks = self
                    .def
                    .lifespan_base
                    .wrapping_add(self.rng.range_i32(self.def.lifespan_delta))
                    .max(1);
                let (pc, ps) = trig_q14(pitch);
                let (yc, ys) = trig_q14(yaw);
                let xy = mul_q14(r, pc);
                let ox = mul_q14(xy, yc);
                let oy = mul_q14(xy, ys);
                let oz = mul_q14(r, ps);
                (
                    [ox, oy, oz],
                    ParticlePhysState::Converging {
                        yaw,
                        yaw_vel,
                        pitch,
                        pitch_vel: 0,
                        radius: r,
                        total_ticks,
                        elapsed: 0,
                    },
                )
            }
            Some(PhysDef::ExplosiveGas {
                vel_base,
                vel_delta,
                radial_accel,
                accel,
                ..
            }) => {
                let speed = vel_base.wrapping_add(self.rng.range_i32(vel_delta));
                let yaw = self.rng.next_u16();
                let pitch = self.rng.next_u16();
                let (pc, ps) = trig_q14(pitch);
                let (yc, ys) = trig_q14(yaw);
                let ox = mul_q14(mul_q14(r, yc), pc);
                let oy = mul_q14(mul_q14(r, ys), pc);
                let oz = mul_q14(r, ps);
                let vx = mul_q14(mul_q14(speed, yc), pc);
                let vy = mul_q14(mul_q14(speed, ys), pc);
                let vz = mul_q14(speed, ps);
                let ax = mul_q14(mul_q14(radial_accel, yc), pc).wrapping_add(accel[0]);
                let ay = mul_q14(mul_q14(radial_accel, ys), pc).wrapping_add(accel[1]);
                let az = mul_q14(radial_accel, ps).wrapping_add(accel[2]);
                (
                    [ox, oy, oz],
                    ParticlePhysState::ExplosiveGas {
                        vel: [vx, vy, vz],
                        acc: [ax, ay, az],
                    },
                )
            }
        };

        let scale_q8 = self
            .def
            .scale_base
            .wrapping_add(self.rng.range_i16(self.def.scale_delta));
        let lifespan_ticks = if (self.def.flags & LPGR_FLAG_HAS_LIFESPAN) != 0 {
            self.def
                .lifespan_base
                .wrapping_add(self.rng.range_i32(self.def.lifespan_delta))
        } else {
            0
        };

        let (anim_idx, kf_ticks_left, anim_loops_left) = if let Some(s) = spri {
            if s.anims.is_empty() {
                (0, 0, 0)
            } else {
                let pick = if s.anims.len() == 1 || s.total_weight == 0 {
                    0
                } else {
                    let roll = u32::from(self.rng.next_u16()) % s.total_weight;
                    let mut acc = 0u32;
                    let mut chosen = 0usize;
                    for (idx, a) in s.anims.iter().enumerate() {
                        acc = acc.saturating_add(a.weight);
                        if roll <= acc {
                            chosen = idx;
                            break;
                        }
                    }
                    chosen
                };
                let anim = &s.anims[pick];
                let d0 = anim.durations.first().copied().unwrap_or(0);
                (pick, d0, anim.loop_count)
            }
        } else {
            (0, 0, 0)
        };

        let world_fixed = [
            self.origin_fixed[0].wrapping_add(offset_fixed[0]),
            self.origin_fixed[1].wrapping_add(offset_fixed[1]),
            self.origin_fixed[2].wrapping_add(offset_fixed[2]),
        ];

        let birth_index = self.next_particle_id;
        let particle_seed = self.base_seed.wrapping_mul(0x9e37_79b9)
            ^ birth_index.wrapping_mul(0x85eb_ca6b)
            ^ 0x27d4_eb2d;
        self.next_particle_id = self.next_particle_id.wrapping_add(1);

        LpgrParticle {
            origin_fixed: self.origin_fixed,
            offset_fixed,
            prev_world_fixed: world_fixed,
            scale_q8,
            age_ticks: 0,
            elapsed_ticks: 0,
            lifespan_ticks,
            anim_idx,
            kf_idx: 0,
            kf_ticks_left,
            anim_loops_left,
            birth_index,
            seed: particle_seed,
            phys_state,
        }
    }

    fn step_particle<F>(
        p: &mut LpgrParticle,
        rng: &mut LocalRng,
        lpgr_flags: u32,
        phys: Option<PhysDef>,
        facing: u16,
        spri: Option<&SpriDef>,
        surface_z_at: &mut F,
    ) -> bool
    where
        F: FnMut(i32, i32) -> i32,
    {
        match (phys, &mut p.phys_state) {
            (
                Some(PhysDef::Linear {
                    flags,
                    accel,
                    accel_delta,
                    ..
                }),
                ParticlePhysState::Linear { vel },
            ) => {
                let jitter = |rng: &mut LocalRng, d: i32| -> i32 {
                    let span = ((i64::from(d) * 2) >> 8) as i32;
                    let r = rng.range_i32(span);
                    (((-i64::from(d) >> 8) + i64::from(r)) << 8) as i32
                };
                let mut ax = accel[0].wrapping_add(jitter(rng, accel_delta[0]));
                let mut ay = accel[1].wrapping_add(jitter(rng, accel_delta[1]));
                let az = accel[2].wrapping_add(jitter(rng, accel_delta[2]));
                if (flags & 2) != 0 {
                    let (rx, ry) = rotate_xy_q16(ax, ay, facing);
                    ax = rx;
                    ay = ry;
                }
                vel[0] = vel[0].wrapping_add(ax);
                vel[1] = vel[1].wrapping_add(ay);
                vel[2] = vel[2].wrapping_add(az);
                p.offset_fixed[0] = p.offset_fixed[0].wrapping_add(vel[0] >> 16);
                p.offset_fixed[1] = p.offset_fixed[1].wrapping_add(vel[1] >> 16);
                p.offset_fixed[2] = p.offset_fixed[2].wrapping_add(vel[2] >> 16);
            }
            (
                Some(PhysDef::Spiral {
                    ang_accel,
                    z_freq,
                    radial_vel,
                    z_accel,
                    ..
                }),
                ParticlePhysState::Spiral {
                    angle,
                    ang_vel,
                    radius,
                    z_amp,
                    period,
                    phase,
                    z_vel,
                },
            ) => {
                *phase = phase.wrapping_add(1) % (*period).max(1);
                *ang_vel = ang_vel.wrapping_add(ang_accel);
                *angle = angle.wrapping_add(*ang_vel);
                *radius = radius.wrapping_add(radial_vel >> 16);
                let (c, s) = trig_q14(*angle);
                p.offset_fixed[0] = mul_q14(*radius, c);
                p.offset_fixed[1] = mul_q14(*radius, s);
                if z_accel == 0 {
                    let z_ang = (z_freq.wrapping_mul(*phase)) as u16;
                    let (zc, _) = trig_q14(z_ang);
                    p.offset_fixed[2] = mul_q14(*z_amp, zc);
                } else {
                    *z_vel = z_vel.wrapping_add(z_accel);
                    p.offset_fixed[2] = p.offset_fixed[2].wrapping_add(*z_vel >> 16);
                }
            }
            (
                Some(PhysDef::Cylindrical { freq, .. }),
                ParticlePhysState::Cylindrical {
                    yaw,
                    yaw_vel,
                    pitch,
                    pitch_vel,
                    radius,
                    period,
                    phase,
                },
            ) => {
                *phase = phase.wrapping_add(1) % (*period).max(1);
                let f_ang = (freq.wrapping_mul(*phase)) as u16;
                let (fc, _) = trig_q14(f_ang);
                let r_eff = mul_q14(*radius, fc);
                *yaw = yaw.wrapping_add(*yaw_vel);
                *pitch = pitch.wrapping_add(*pitch_vel);
                let (pc, ps) = trig_q14(*pitch);
                let (yc, ys) = trig_q14(*yaw);
                let xy = mul_q14(r_eff, pc);
                p.offset_fixed[0] = mul_q14(xy, yc);
                p.offset_fixed[1] = mul_q14(xy, ys);
                p.offset_fixed[2] = mul_q14(r_eff, ps);
            }
            (
                Some(PhysDef::PointAttractor {
                    flags,
                    max_vel,
                    accel,
                    z_off,
                }),
                ParticlePhysState::PointAttractor { vel },
            ) => {
                let limit = max_vel.saturating_abs();
                let ax = p.offset_fixed[0].wrapping_mul(accel.wrapping_neg());
                let ay = p.offset_fixed[1].wrapping_mul(accel.wrapping_neg());
                vel[0] = vel[0].wrapping_add(ax).clamp(-limit, limit);
                vel[1] = vel[1].wrapping_add(ay).clamp(-limit, limit);
                p.offset_fixed[0] = p.offset_fixed[0].wrapping_add(vel[0] >> 16);
                p.offset_fixed[1] = p.offset_fixed[1].wrapping_add(vel[1] >> 16);
                if (flags & 1) != 0 {
                    let wx = p.origin_fixed[0].wrapping_add(p.offset_fixed[0]);
                    let wy = p.origin_fixed[1].wrapping_add(p.offset_fixed[1]);
                    let gz = surface_z_at(wx, wy);
                    p.offset_fixed[2] = gz
                        .wrapping_add(i32::from(z_off))
                        .wrapping_sub(p.origin_fixed[2]);
                }
            }
            (
                Some(PhysDef::Converging { flags, .. }),
                ParticlePhysState::Converging {
                    yaw,
                    yaw_vel,
                    pitch,
                    pitch_vel,
                    radius,
                    total_ticks,
                    elapsed,
                },
            ) => {
                *elapsed = elapsed.saturating_add(1).clamp(0, (*total_ticks).max(1));
                let num = if (flags & 1) != 0 {
                    *elapsed
                } else {
                    total_ticks.saturating_sub(*elapsed)
                };
                let r_eff =
                    (i64::from(*radius) * i64::from(num) / i64::from((*total_ticks).max(1))) as i32;
                *yaw = yaw.wrapping_add(*yaw_vel);
                *pitch = pitch.wrapping_add(*pitch_vel);
                let (pc, ps) = trig_q14(*pitch);
                let (yc, ys) = trig_q14(*yaw);
                let xy = mul_q14(r_eff, pc);
                p.offset_fixed[0] = mul_q14(xy, yc);
                p.offset_fixed[1] = mul_q14(xy, ys);
                p.offset_fixed[2] = mul_q14(r_eff, ps);
            }
            (
                Some(PhysDef::ExplosiveGas { drag, .. }),
                ParticlePhysState::ExplosiveGas { vel, acc },
            ) => {
                p.offset_fixed[0] = p.offset_fixed[0].wrapping_add(vel[0]);
                p.offset_fixed[1] = p.offset_fixed[1].wrapping_add(vel[1]);
                p.offset_fixed[2] = p.offset_fixed[2].wrapping_add(vel[2]);
                let d = i64::from(drag);
                vel[0] = (((i64::from(vel[0]) * d) >> 8) as i32).wrapping_add(acc[0]);
                vel[1] = (((i64::from(vel[1]) * d) >> 8) as i32).wrapping_add(acc[1]);
                vel[2] = (((i64::from(vel[2]) * d) >> 8) as i32).wrapping_add(acc[2]);
            }
            _ => {}
        }

        if (lpgr_flags & LPGR_FLAG_DIES_BELOW_SURFACE) != 0 {
            let w = p.world_fixed();
            if w[2] < surface_z_at(w[0], w[1]) {
                return false;
            }
        }

        p.elapsed_ticks = p.elapsed_ticks.saturating_add(1);

        if (lpgr_flags & (LPGR_FLAG_HAS_LIFESPAN | LPGR_FLAG_TRACKS_AGE)) != 0 {
            p.age_ticks = p.age_ticks.saturating_add(1);
            if (lpgr_flags & LPGR_FLAG_HAS_LIFESPAN) != 0 && p.age_ticks > p.lifespan_ticks {
                return false;
            }
        }

        if (lpgr_flags & LPGR_FLAG_STATIC_ANIM) == 0
            && let Some(s) = spri
            && let Some(anim) = s.anims.get(p.anim_idx)
            && !anim.durations.is_empty()
        {
            if (anim.flags & 4) != 0 {
                p.anim_loops_left = p.anim_loops_left.saturating_sub(1);
                if p.anim_loops_left < 1 {
                    return false;
                }
            }
            p.kf_ticks_left = p.kf_ticks_left.saturating_sub(1);
            let mut guard = 0usize;
            while p.kf_ticks_left < 1 && guard < anim.durations.len().saturating_add(1) {
                guard += 1;
                if p.kf_idx + 1 < anim.durations.len() {
                    p.kf_idx += 1;
                    let d = anim.durations[p.kf_idx];
                    if d <= 0 {
                        p.kf_ticks_left = 0;
                        break;
                    }
                    p.kf_ticks_left = p.kf_ticks_left.saturating_add(d);
                } else {
                    if (anim.flags & 2) != 0 {
                        p.anim_loops_left = p.anim_loops_left.saturating_sub(1);
                        if p.anim_loops_left < 1 {
                            return false;
                        }
                    }
                    p.kf_idx = 0;
                    let d = anim.durations[0];
                    if d <= 0 {
                        p.kf_ticks_left = 0;
                        break;
                    }
                    p.kf_ticks_left = p.kf_ticks_left.saturating_add(d);
                }
            }
        }

        true
    }

    pub fn group_remaining_ticks(&self) -> Option<i32> {
        let flags = self.def.flags;
        let fade_out_len = if (flags & LPGR_FLAG_HAS_FADE_OUT) != 0 {
            self.fade_out_ticks.max(0)
        } else {
            1
        };
        match self.state {
            LpgrGroupState::Dead => Some(0),
            LpgrGroupState::FadeOut => {
                if (flags & LPGR_FLAG_HAS_FADE_OUT) == 0 {
                    Some(1)
                } else if self.fade_out_ticks > 0 {
                    Some((self.fade_out_ticks - self.state_ticks).max(1))
                } else {
                    None
                }
            }
            LpgrGroupState::Active => {
                if (flags & LPGR_FLAG_HAS_DURATION) != 0 {
                    Some(
                        self.duration_ticks
                            .max(0)
                            .saturating_add(1)
                            .saturating_add(fade_out_len),
                    )
                } else {
                    None
                }
            }
            LpgrGroupState::FadeIn => {
                if (flags & LPGR_FLAG_HAS_DURATION) != 0 {
                    let fade_in_left = (self
                        .delay_ticks
                        .saturating_add(self.fade_in_ticks)
                        .saturating_sub(self.state_ticks))
                    .max(1);
                    Some(
                        fade_in_left
                            .saturating_add(self.duration_ticks.max(0))
                            .saturating_add(1)
                            .saturating_add(fade_out_len),
                    )
                } else {
                    None
                }
            }
        }
    }

    pub fn particle_remaining_ticks(
        &self,
        p: &LpgrParticle,
        spri: Option<&SpriDef>,
    ) -> Option<i32> {
        let flags = self.def.flags;
        let mut best: Option<i32> = None;
        let mut tighten = |rem: i32| {
            let r = rem.max(1);
            best = Some(best.map_or(r, |cur| cur.min(r)));
        };

        if (flags & LPGR_FLAG_HAS_LIFESPAN) != 0 {
            tighten(
                p.lifespan_ticks
                    .saturating_sub(p.age_ticks)
                    .saturating_add(1),
            );
        }

        if (flags & LPGR_FLAG_STATIC_ANIM) == 0
            && let Some(s) = spri
            && let Some(anim) = s.anims.get(p.anim_idx)
            && !anim.durations.is_empty()
        {
            if (anim.flags & 4) != 0 {
                tighten(p.anim_loops_left);
            } else if (anim.flags & 2) != 0 {
                let cur_rem = p.kf_ticks_left.max(1);
                let tail_rem: i32 = anim
                    .durations
                    .iter()
                    .skip(p.kf_idx.saturating_add(1))
                    .map(|&d| d.max(1))
                    .fold(0i32, i32::saturating_add);
                let loop_dur: i32 = anim
                    .durations
                    .iter()
                    .map(|&d| d.max(1))
                    .fold(0i32, i32::saturating_add);
                let extra_loops = p
                    .anim_loops_left
                    .saturating_sub(1)
                    .max(0)
                    .saturating_mul(loop_dur);
                tighten(cur_rem.saturating_add(tail_rem).saturating_add(extra_loops));
            }
        }

        if let Some(g_rem) = self.group_remaining_ticks() {
            tighten(g_rem);
        }

        best
    }

    pub fn particle_life_progress(
        &self,
        p: &LpgrParticle,
        spri: Option<&SpriDef>,
        alpha: f32,
    ) -> f32 {
        let a = alpha.clamp(0.0, 1.0);
        if let Some(rem) = self.particle_remaining_ticks(p, spri) {
            let total = p.elapsed_ticks.saturating_add(rem).max(1) as f32;
            ((p.elapsed_ticks as f32 + a) / total).clamp(0.0, 1.0)
        } else {
            let fallback_life = if p.lifespan_ticks > 0 {
                p.lifespan_ticks as f32
            } else {
                self.def.lifespan_base.max(20) as f32
            };
            ((p.elapsed_ticks as f32 + a) / fallback_life.max(1.0)).clamp(0.0, 1.0)
        }
    }

    pub fn group_life_progress(&self, spri: Option<&SpriDef>, alpha: f32) -> f32 {
        let a = alpha.clamp(0.0, 1.0);
        let mut max_rem: Option<i32> = None;
        for p in &self.particles {
            if let Some(r) = self.particle_remaining_ticks(p, spri) {
                max_rem = Some(max_rem.map_or(r, |cur| cur.max(r)));
            }
        }

        if self.state == LpgrGroupState::FadeIn && (self.def.flags & LPGR_FLAG_FADE_IN_COUNT) != 0 {
            let fade_in_left = self
                .delay_ticks
                .saturating_add(self.fade_in_ticks)
                .saturating_sub(self.state_ticks)
                .max(0);
            let mut est_p_life: Option<i32> = None;
            if (self.def.flags & LPGR_FLAG_HAS_LIFESPAN) != 0 {
                est_p_life = Some(
                    self.def
                        .lifespan_base
                        .saturating_add(self.def.lifespan_delta.max(0))
                        .saturating_add(1)
                        .max(1),
                );
            }
            if (self.def.flags & LPGR_FLAG_STATIC_ANIM) == 0
                && let Some(s) = spri
            {
                let mut max_anim: Option<i32> = None;
                for anim in &s.anims {
                    if anim.durations.is_empty() {
                        continue;
                    }
                    let d = if (anim.flags & 4) != 0 {
                        Some(anim.loop_count.max(1))
                    } else if (anim.flags & 2) != 0 {
                        let loop_dur: i32 = anim
                            .durations
                            .iter()
                            .map(|&d| d.max(1))
                            .fold(0i32, i32::saturating_add);
                        Some(loop_dur.saturating_mul(anim.loop_count.max(1)))
                    } else {
                        None
                    };
                    if let Some(dv) = d {
                        max_anim = Some(max_anim.map_or(dv, |cur| cur.max(dv)));
                    }
                }
                if let Some(am) = max_anim {
                    est_p_life = Some(est_p_life.map_or(am, |cur| cur.min(am)));
                }
            }
            if let Some(el) = est_p_life {
                let mut est_rem = fade_in_left.saturating_add(el);
                if let Some(g_rem) = self.group_remaining_ticks() {
                    est_rem = est_rem.min(g_rem);
                }
                max_rem = Some(max_rem.map_or(est_rem, |cur| cur.max(est_rem)));
            }
        }

        if let Some(rem) = max_rem {
            let total = self.total_ticks.saturating_add(rem).max(1) as f32;
            ((self.total_ticks as f32 + a) / total).clamp(0.0, 1.0)
        } else {
            let fallback = self.def.lifespan_base.max(20) as f32;
            ((self.total_ticks as f32 + a) / fallback).clamp(0.0, 1.0)
        }
    }

    pub fn emit_billboards<'a, F, G>(
        &self,
        spri: &SpriDef,
        frame_for_layer: F,
        fixed_to_world: G,
        render_alpha: f32,
        out: &mut Vec<BillboardInstance>,
    ) where
        F: FnMut(usize) -> Option<&'a AtlasFrame>,
        G: FnMut(f32, f32, f32) -> [f32; 3],
    {
        self.emit_billboards_oriented(
            spri,
            frame_for_layer,
            fixed_to_world,
            None,
            render_alpha,
            out,
        );
    }

    pub fn emit_billboards_oriented<'a, F, G>(
        &self,
        spri: &SpriDef,
        mut frame_for_layer: F,
        mut fixed_to_world: G,
        camera_basis: Option<([f32; 3], [f32; 3])>,
        render_alpha: f32,
        out: &mut Vec<BillboardInstance>,
    ) where
        F: FnMut(usize) -> Option<&'a AtlasFrame>,
        G: FnMut(f32, f32, f32) -> [f32; 3],
    {
        if self.state == LpgrGroupState::Dead || self.particles.is_empty() {
            return;
        }
        let alpha = render_alpha.clamp(0.0, 1.0);
        let group_fade = self.group_fade;
        let [or, og, ob] = self.owner_color;
        let radial_rot = (self.def.flags & LPGR_FLAG_RADIAL_ROTATION) != 0;

        for p in &self.particles {
            let Some(anim) = spri.anims.get(p.anim_idx) else {
                continue;
            };
            if anim.colors.is_empty() {
                continue;
            }
            let kf = p.kf_idx.min(anim.colors.len() - 1);
            let next_kf = if kf + 1 < anim.colors.len() {
                kf + 1
            } else if (anim.flags & 2) != 0 && p.anim_loops_left < 2 {
                kf
            } else {
                0
            };
            let dur = anim.durations.get(kf).copied().unwrap_or(0);
            let frac = if dur <= 0 {
                0.0
            } else {
                (1.0 - (p.kf_ticks_left as f32 + (1.0 - alpha)) / dur as f32).clamp(0.0, 1.0)
            };

            let c0 = anim.colors[kf];
            let c1 = anim.colors[next_kf];
            let tint = [
                ((c0[0] + (c1[0] - c0[0]) * frac) * or * group_fade).clamp(0.0, 1.0),
                ((c0[1] + (c1[1] - c0[1]) * frac) * og * group_fade).clamp(0.0, 1.0),
                ((c0[2] + (c1[2] - c0[2]) * frac) * ob * group_fade).clamp(0.0, 1.0),
                ((c0[3] + (c1[3] - c0[3]) * frac) * group_fade).clamp(0.0, 1.0),
            ];

            let s0 = anim.scales.get(kf).copied().unwrap_or(1.0);
            let s1 = anim.scales.get(next_kf).copied().unwrap_or(s0);
            let kf_scale = s0 + (s1 - s0) * frac;
            let eff_scale_q8 = self.scale_override.unwrap_or(p.scale_q8);
            let total_scale = (f32::from(eff_scale_q8) / 256.0) * kf_scale;
            if total_scale <= 1e-4 {
                continue;
            }

            let cur = p.world_fixed();
            let prev = p.prev_world_fixed;
            let ix = prev[0] as f32 + (cur[0] - prev[0]) as f32 * alpha;
            let iy = prev[1] as f32 + (cur[1] - prev[1]) as f32 * alpha;
            let iz = prev[2] as f32 + (cur[2] - prev[2]) as f32 * alpha;
            let position = fixed_to_world(ix, iy, iz);

            let r0 = anim.rotations_rad.get(kf).copied().unwrap_or(0.0);
            let r1 = anim.rotations_rad.get(next_kf).copied().unwrap_or(r0);
            let mut rot_rad = -(r0 + (r1 - r0) * frac);
            if radial_rot && let Some((cam_right, cam_up)) = camera_basis {
                let d_world = [
                    -(p.offset_fixed[0] as f32) / 512.0,
                    p.offset_fixed[2] as f32 / 512.0,
                    p.offset_fixed[1] as f32 / 512.0,
                ];
                let rx = d_world[0] * cam_right[0]
                    + d_world[1] * cam_right[1]
                    + d_world[2] * cam_right[2];
                let ry = d_world[0] * cam_up[0] + d_world[1] * cam_up[1] + d_world[2] * cam_up[2];
                if rx * rx + ry * ry > 1e-8 {
                    rot_rad += (-rx).atan2(ry);
                }
            }
            rot_rad = rot_rad.rem_euclid(TAU);

            let layer_idx = anim.layer_indices.get(kf).copied().unwrap_or(0);
            let Some(layer) = spri.layers.get(layer_idx).or_else(|| spri.layers.first()) else {
                continue;
            };
            let Some(frame) = frame_for_layer(layer_idx.min(spri.layers.len().saturating_sub(1)))
            else {
                continue;
            };

            out.push(
                BillboardInstance {
                    position,
                    flags: M3_BILLBOARD_FLAG_PREMULT_ADDITIVE,
                    size: [
                        layer.base_size[0] * total_scale,
                        layer.base_size[1] * total_scale,
                    ],
                    uv_min: frame.uv_min,
                    uv_max: frame.uv_max,
                    tint,
                    anchor: layer.anchor,
                    media: [rot_rad, 0.0, 0.0, 0.0],
                    shade_kpqr: [1.0, 0.0, 0.0, 0.0],
                    shade_xyz: [0.0; 4],
                }
                .with_layer(frame.layer)
                .with_atlas_shard(frame.shard),
            );
        }
    }
}

#[cfg(test)]
mod tests {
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
}
