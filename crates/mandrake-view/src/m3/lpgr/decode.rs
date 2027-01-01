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
