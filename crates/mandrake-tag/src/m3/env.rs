use mandrake_common::{FourCC, M2Error};

use crate::parse::{be_i16, be_i32, be_u16, be_u32, optional_fourcc, until_nul};

fn patch_optional_fourcc(buf: &mut [u8], offset: usize, value: Option<FourCC>) {
    match value {
        Some(fcc) => buf[offset..offset + 4].copy_from_slice(&fcc.0),
        None => {
            if optional_fourcc(buf, offset).is_some() {
                buf[offset..offset + 4].copy_from_slice(&0xffff_ffffu32.to_be_bytes());
            }
        }
    }
}

fn decode_mac_text(data: &[u8]) -> String {
    let bytes = until_nul(data);
    let mut normalized = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            normalized.push(b'\n');
            if bytes.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
        } else {
            normalized.push(bytes[i]);
        }
        i += 1;
    }
    mandrake_common::mac_roman::decode(&normalized)
}

fn encode_mac_text(text: &str) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    mandrake_common::mac_roman::encode(&normalized)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3TextTag {
    pub text: String,
}

impl M3TextTag {
    pub fn from_bytes(data: &[u8]) -> Self {
        Self {
            text: decode_mac_text(data),
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        encode_mac_text(&self.text)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3TempTag {
    pub text: String,
}

impl M3TempTag {
    pub fn from_bytes(data: &[u8]) -> Self {
        Self {
            text: decode_mac_text(data),
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        encode_mac_text(&self.text)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3MediTexLayer {
    pub wobble_scale: i16,
    pub wobble_speed: i16,
    pub base_scale: [i16; 2],
    pub base_speed: [i16; 2],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3MediTag {
    pub raw: [u8; Self::SIZE],
    pub flags: u32,
    pub texture_stack: Option<FourCC>,
    pub projectile_groups: [Option<FourCC>; Self::PROJECTILE_GROUP_COUNT],
    pub reflection_tint_fraction: i16,
    pub reflection_tint_color: [u16; 3],
    pub surface_effect_density: u16,
    pub surface_effect_lpgr: Option<FourCC>,
    pub wobble_magnitude: [i16; 3],
    pub wobble_phase_multiplier: [i16; 3],
    pub effects_per_cell: i16,
    pub time_between_building_effects: i16,
    pub reflection_transparency: u16,
    pub min_opacity: i16,
    pub max_opacity: i16,
    pub max_opacity_depth: i16,
    pub spec_min: u16,
    pub spec_max: u16,
    pub emboss_fraction: i16,
    pub tex_layers: [M3MediTexLayer; 4],
}

impl Default for M3MediTag {
    fn default() -> Self {
        let mut raw = [0u8; Self::SIZE];
        let unset = 0xffff_ffffu32.to_be_bytes();
        raw[0x04..0x08].copy_from_slice(&unset);
        for i in 0..Self::PROJECTILE_GROUP_COUNT {
            raw[0x18 + i * 4..0x1c + i * 4].copy_from_slice(&unset);
        }
        raw[0x64..0x68].copy_from_slice(&unset);
        Self::from_bytes(&raw).expect("default medi is 256 bytes")
    }
}

impl M3MediTag {
    pub const SIZE: usize = 256;
    pub const PROJECTILE_GROUP_COUNT: usize = 16;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() != Self::SIZE {
            return Err(M2Error::TagParse(format!(
                "M3 medi unexpected size: {} bytes (expected {})",
                data.len(),
                Self::SIZE
            )));
        }
        let mut raw = [0u8; Self::SIZE];
        raw.copy_from_slice(data);

        let tex_layers = std::array::from_fn(|i| {
            let base = 0x86 + i * 12;
            M3MediTexLayer {
                wobble_scale: be_i16(data, base).unwrap(),
                wobble_speed: be_i16(data, base + 2).unwrap(),
                base_scale: [
                    be_i16(data, base + 4).unwrap(),
                    be_i16(data, base + 6).unwrap(),
                ],
                base_speed: [
                    be_i16(data, base + 8).unwrap(),
                    be_i16(data, base + 10).unwrap(),
                ],
            }
        });

        Ok(Self {
            raw,
            flags: be_u32(data, 0x00).unwrap(),
            texture_stack: optional_fourcc(data, 0x04),
            projectile_groups: std::array::from_fn(|i| optional_fourcc(data, 0x18 + i * 4)),
            reflection_tint_fraction: be_i16(data, 0x58).unwrap(),
            reflection_tint_color: [
                be_u16(data, 0x5a).unwrap(),
                be_u16(data, 0x5c).unwrap(),
                be_u16(data, 0x5e).unwrap(),
            ],
            surface_effect_density: be_u16(data, 0x62).unwrap(),
            surface_effect_lpgr: optional_fourcc(data, 0x64),
            wobble_magnitude: [
                be_i16(data, 0x68).unwrap(),
                be_i16(data, 0x6a).unwrap(),
                be_i16(data, 0x6c).unwrap(),
            ],
            wobble_phase_multiplier: [
                be_i16(data, 0x6e).unwrap(),
                be_i16(data, 0x70).unwrap(),
                be_i16(data, 0x72).unwrap(),
            ],
            effects_per_cell: be_i16(data, 0x74).unwrap(),
            time_between_building_effects: be_i16(data, 0x76).unwrap(),
            reflection_transparency: be_u16(data, 0x78).unwrap(),
            min_opacity: be_i16(data, 0x7a).unwrap(),
            max_opacity: be_i16(data, 0x7c).unwrap(),
            max_opacity_depth: be_i16(data, 0x7e).unwrap(),
            spec_min: be_u16(data, 0x80).unwrap(),
            spec_max: be_u16(data, 0x82).unwrap(),
            emboss_fraction: be_i16(data, 0x84).unwrap(),
            tex_layers,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.raw;
        out[0x00..0x04].copy_from_slice(&self.flags.to_be_bytes());
        patch_optional_fourcc(&mut out, 0x04, self.texture_stack);
        for (i, &pg) in self.projectile_groups.iter().enumerate() {
            patch_optional_fourcc(&mut out, 0x18 + i * 4, pg);
        }
        out[0x58..0x5a].copy_from_slice(&self.reflection_tint_fraction.to_be_bytes());
        out[0x5a..0x5c].copy_from_slice(&self.reflection_tint_color[0].to_be_bytes());
        out[0x5c..0x5e].copy_from_slice(&self.reflection_tint_color[1].to_be_bytes());
        out[0x5e..0x60].copy_from_slice(&self.reflection_tint_color[2].to_be_bytes());
        out[0x62..0x64].copy_from_slice(&self.surface_effect_density.to_be_bytes());
        patch_optional_fourcc(&mut out, 0x64, self.surface_effect_lpgr);
        for i in 0..3 {
            out[0x68 + i * 2..0x6a + i * 2]
                .copy_from_slice(&self.wobble_magnitude[i].to_be_bytes());
            out[0x6e + i * 2..0x70 + i * 2]
                .copy_from_slice(&self.wobble_phase_multiplier[i].to_be_bytes());
        }
        out[0x74..0x76].copy_from_slice(&self.effects_per_cell.to_be_bytes());
        out[0x76..0x78].copy_from_slice(&self.time_between_building_effects.to_be_bytes());
        out[0x78..0x7a].copy_from_slice(&self.reflection_transparency.to_be_bytes());
        out[0x7a..0x7c].copy_from_slice(&self.min_opacity.to_be_bytes());
        out[0x7c..0x7e].copy_from_slice(&self.max_opacity.to_be_bytes());
        out[0x7e..0x80].copy_from_slice(&self.max_opacity_depth.to_be_bytes());
        out[0x80..0x82].copy_from_slice(&self.spec_min.to_be_bytes());
        out[0x82..0x84].copy_from_slice(&self.spec_max.to_be_bytes());
        out[0x84..0x86].copy_from_slice(&self.emboss_fraction.to_be_bytes());
        for (i, layer) in self.tex_layers.iter().enumerate() {
            let base = 0x86 + i * 12;
            out[base..base + 2].copy_from_slice(&layer.wobble_scale.to_be_bytes());
            out[base + 2..base + 4].copy_from_slice(&layer.wobble_speed.to_be_bytes());
            out[base + 4..base + 6].copy_from_slice(&layer.base_scale[0].to_be_bytes());
            out[base + 6..base + 8].copy_from_slice(&layer.base_scale[1].to_be_bytes());
            out[base + 8..base + 10].copy_from_slice(&layer.base_speed[0].to_be_bytes());
            out[base + 10..base + 12].copy_from_slice(&layer.base_speed[1].to_be_bytes());
        }
        out.to_vec()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3AmsoTag {
    pub raw: [u8; Self::SIZE],
    pub flags: u32,
    pub inner_radius: i16,
    pub outer_radius: i16,
    pub period_lower_bound: i16,
    pub period_delta: i16,
    pub sound_tags: [Option<FourCC>; Self::SOUND_COUNT],
    pub random_sound_radius: i16,
}

impl Default for M3AmsoTag {
    fn default() -> Self {
        let mut raw = [0u8; Self::SIZE];
        let unset = 0xffff_ffffu32.to_be_bytes();
        for i in 0..Self::SOUND_COUNT {
            raw[0x0c + i * 4..0x10 + i * 4].copy_from_slice(&unset);
        }
        Self::from_bytes(&raw).expect("default amso is 64 bytes")
    }
}

impl M3AmsoTag {
    pub const SIZE: usize = 64;
    pub const SOUND_COUNT: usize = 6;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() != Self::SIZE {
            return Err(M2Error::TagParse(format!(
                "M3 amso unexpected size: {} bytes (expected {})",
                data.len(),
                Self::SIZE
            )));
        }
        let mut raw = [0u8; Self::SIZE];
        raw.copy_from_slice(data);
        Ok(Self {
            raw,
            flags: be_u32(data, 0x00).unwrap(),
            inner_radius: be_i16(data, 0x04).unwrap(),
            outer_radius: be_i16(data, 0x06).unwrap(),
            period_lower_bound: be_i16(data, 0x08).unwrap(),
            period_delta: be_i16(data, 0x0a).unwrap(),
            sound_tags: std::array::from_fn(|i| optional_fourcc(data, 0x0c + i * 4)),
            random_sound_radius: be_i16(data, 0x24).unwrap(),
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.raw;
        out[0x00..0x04].copy_from_slice(&self.flags.to_be_bytes());
        out[0x04..0x06].copy_from_slice(&self.inner_radius.to_be_bytes());
        out[0x06..0x08].copy_from_slice(&self.outer_radius.to_be_bytes());
        out[0x08..0x0a].copy_from_slice(&self.period_lower_bound.to_be_bytes());
        out[0x0a..0x0c].copy_from_slice(&self.period_delta.to_be_bytes());
        for (i, &tag) in self.sound_tags.iter().enumerate() {
            patch_optional_fourcc(&mut out, 0x0c + i * 4, tag);
        }
        out[0x24..0x26].copy_from_slice(&self.random_sound_radius.to_be_bytes());
        out.to_vec()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3WindTag {
    pub raw: [u8; Self::SIZE],
    pub flags: u32,
    pub time_between_adjustments_lower_bound: i32,
    pub time_between_adjustments_delta: i32,
    pub maximum_adjustment_per_tick: i32,
    pub velocity_lower_bound: [i32; 3],
    pub velocity_delta: [i32; 3],
}

impl Default for M3WindTag {
    fn default() -> Self {
        Self::from_bytes(&[0u8; Self::SIZE]).expect("default wind is 128 bytes")
    }
}

impl M3WindTag {
    pub const SIZE: usize = 128;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() != Self::SIZE {
            return Err(M2Error::TagParse(format!(
                "M3 wind unexpected size: {} bytes (expected {})",
                data.len(),
                Self::SIZE
            )));
        }
        let mut raw = [0u8; Self::SIZE];
        raw.copy_from_slice(data);
        Ok(Self {
            raw,
            flags: be_u32(data, 0x00).unwrap(),
            time_between_adjustments_lower_bound: be_i32(data, 0x04).unwrap(),
            time_between_adjustments_delta: be_i32(data, 0x08).unwrap(),
            maximum_adjustment_per_tick: be_i32(data, 0x0c).unwrap(),
            velocity_lower_bound: [
                be_i32(data, 0x10).unwrap(),
                be_i32(data, 0x14).unwrap(),
                be_i32(data, 0x18).unwrap(),
            ],
            velocity_delta: [
                be_i32(data, 0x1c).unwrap(),
                be_i32(data, 0x20).unwrap(),
                be_i32(data, 0x24).unwrap(),
            ],
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.raw;
        out[0x00..0x04].copy_from_slice(&self.flags.to_be_bytes());
        out[0x04..0x08].copy_from_slice(&self.time_between_adjustments_lower_bound.to_be_bytes());
        out[0x08..0x0c].copy_from_slice(&self.time_between_adjustments_delta.to_be_bytes());
        out[0x0c..0x10].copy_from_slice(&self.maximum_adjustment_per_tick.to_be_bytes());
        for i in 0..3 {
            out[0x10 + i * 4..0x14 + i * 4]
                .copy_from_slice(&self.velocity_lower_bound[i].to_be_bytes());
            out[0x1c + i * 4..0x20 + i * 4].copy_from_slice(&self.velocity_delta[i].to_be_bytes());
        }
        out.to_vec()
    }
}
