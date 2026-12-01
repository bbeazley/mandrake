use mandrake_common::{FourCC, M2Error};

use crate::m3::be_f32;
use crate::parse::{be_u32, optional_fourcc};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpriLayer {
    pub quad_xy: [[f32; 2]; 4],
    pub quad_uv: [[f32; 2]; 4],
    pub texture_stack: Option<FourCC>,
    pub stack_index: u32,
    pub texture_index: u32,
}

impl SpriLayer {
    pub const SIZE: usize = 0x80;
}

const KEYFRAME_SIZE: usize = 36;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpriAnimation {
    pub keyframe_count: u32,
    pub duration: u32,
    pub flags: u32,
    pub layer_indices: Vec<u32>,
    pub durations: Vec<u32>,
    pub colors: Vec<[f32; 4]>,
    pub scales: Vec<f32>,
}

impl SpriAnimation {
    pub const HEADER_SIZE: usize = 40;
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpriTag {
    pub flags: u32,
    pub layers: Vec<SpriLayer>,
    pub animations: Vec<SpriAnimation>,
}

impl SpriTag {
    pub const HEADER_SIZE: usize = 0x1c;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() < Self::HEADER_SIZE {
            return Err(M2Error::TagParse(format!(
                "spri tag too short: {} < {}",
                data.len(),
                Self::HEADER_SIZE
            )));
        }
        let layer_count = be_u32(data, 0).unwrap() as usize;
        let anim_count = be_u32(data, 4).unwrap() as usize;
        let flags = be_u32(data, 8).unwrap();

        let layers_end = Self::HEADER_SIZE
            .checked_add(
                layer_count
                    .checked_mul(SpriLayer::SIZE)
                    .ok_or_else(|| M2Error::TagParse("spri layer count overflow".to_string()))?,
            )
            .ok_or_else(|| M2Error::TagParse("spri layers range overflow".to_string()))?;
        if layers_end > data.len() {
            return Err(M2Error::TagParse(format!(
                "spri layers truncated: need {layers_end}, got {}",
                data.len()
            )));
        }

        let mut layers = Vec::with_capacity(layer_count);
        for i in 0..layer_count {
            let base = Self::HEADER_SIZE + i * SpriLayer::SIZE;
            let quad_xy = std::array::from_fn(|v| {
                [
                    be_f32(data, base + v * 8).unwrap(),
                    be_f32(data, base + v * 8 + 4).unwrap(),
                ]
            });
            let quad_uv = std::array::from_fn(|v| {
                [
                    be_f32(data, base + 0x20 + v * 8).unwrap(),
                    be_f32(data, base + 0x20 + v * 8 + 4).unwrap(),
                ]
            });
            let texture_stack = optional_fourcc(data, base + 0x60);
            let stack_index = be_u32(data, base + 0x64).unwrap();
            let texture_index = be_u32(data, base + 0x68).unwrap();
            layers.push(SpriLayer {
                quad_xy,
                quad_uv,
                texture_stack,
                stack_index,
                texture_index,
            });
        }

        let anim_headers_end = layers_end
            .checked_add(
                anim_count
                    .checked_mul(SpriAnimation::HEADER_SIZE)
                    .ok_or_else(|| {
                        M2Error::TagParse("spri animation count overflow".to_string())
                    })?,
            )
            .ok_or_else(|| M2Error::TagParse("spri animation header range overflow".to_string()))?;
        if anim_headers_end > data.len() {
            return Err(M2Error::TagParse(format!(
                "spri animation headers truncated: need {anim_headers_end}, got {}",
                data.len()
            )));
        }

        let mut anim_meta = Vec::with_capacity(anim_count);
        let mut total_keyframes = 0usize;
        for i in 0..anim_count {
            let base = layers_end + i * SpriAnimation::HEADER_SIZE;
            let keyframe_count = be_u32(data, base).unwrap();
            let duration = be_u32(data, base + 4).unwrap();
            let anim_flags = be_u32(data, base + 8).unwrap();
            total_keyframes = total_keyframes
                .checked_add(keyframe_count as usize)
                .ok_or_else(|| M2Error::TagParse("spri keyframe count overflow".to_string()))?;
            anim_meta.push((keyframe_count, duration, anim_flags));
        }

        let keyframes_end = anim_headers_end
            .checked_add(
                total_keyframes
                    .checked_mul(KEYFRAME_SIZE)
                    .ok_or_else(|| M2Error::TagParse("spri keyframe size overflow".to_string()))?,
            )
            .ok_or_else(|| M2Error::TagParse("spri keyframes range overflow".to_string()))?;
        if keyframes_end > data.len() {
            return Err(M2Error::TagParse(format!(
                "spri keyframes truncated: need {keyframes_end}, got {}",
                data.len()
            )));
        }

        let mut animations = Vec::with_capacity(anim_count);
        let mut kf_pos = anim_headers_end;
        for (keyframe_count, duration, anim_flags) in anim_meta {
            let n = keyframe_count as usize;
            let block_start = kf_pos;
            kf_pos += n * KEYFRAME_SIZE;
            let layer_indices = (0..n)
                .map(|i| be_u32(data, block_start + i * 4).unwrap())
                .collect();
            let dur_off = block_start + n * 4;
            let durations = (0..n)
                .map(|i| be_u32(data, dur_off + i * 4).unwrap())
                .collect();
            let col_off = dur_off + n * 4;
            let colors = (0..n)
                .map(|i| {
                    [
                        be_f32(data, col_off + i * 16).unwrap(),
                        be_f32(data, col_off + i * 16 + 4).unwrap(),
                        be_f32(data, col_off + i * 16 + 8).unwrap(),
                        be_f32(data, col_off + i * 16 + 12).unwrap(),
                    ]
                })
                .collect();
            let scale_off = col_off + n * 16 + n * 8;
            let scales = (0..n)
                .map(|i| be_f32(data, scale_off + i * 4).unwrap())
                .collect();
            animations.push(SpriAnimation {
                keyframe_count,
                duration,
                flags: anim_flags,
                layer_indices,
                durations,
                colors,
                scales,
            });
        }

        Ok(Self {
            flags,
            layers,
            animations,
        })
    }
}
