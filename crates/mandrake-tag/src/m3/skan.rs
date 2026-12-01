use mandrake_common::M2Error;

use crate::m3::be_f32;
use crate::parse::{be_i16, be_i32, be_u16, be_u32, until_nul};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SkanBone {
    pub name: String,
    pub bind_position: [f32; 3],
    pub bind_rotation: [f32; 4],
    pub parent_index: i32,
}

impl SkanBone {
    pub const SIZE: usize = 0x60;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkanBonePose {
    pub position: [i16; 3],
    pub rotation: [i16; 4],
}

impl SkanBonePose {
    pub const SIZE: usize = 14;
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkanFrame {
    pub header_words: [u16; 6],
    pub bones: Vec<SkanBonePose>,
}

impl SkanFrame {
    pub const HEADER_SIZE: usize = 12;

    pub fn stride(bone_count: usize) -> Option<usize> {
        let raw = Self::HEADER_SIZE.checked_add(bone_count.checked_mul(SkanBonePose::SIZE)?)?;
        // Each frame record is padded up to 4-byte alignment in the serialized tag.
        raw.checked_add(3).map(|v| v & !3)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SkanAnimation {
    pub name: String,
    pub frame_count: u16,
    pub flags: u16,
    pub pos_shift: i16,
    pub scale: [f32; 3],
    pub frames: Vec<SkanFrame>,
}

impl SkanAnimation {
    pub const HEADER_SIZE: usize = 0x54;

    pub fn position_scale(&self) -> f32 {
        2.0f32.powi(-i32::from(self.pos_shift.clamp(-24, 24)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkanStateAnim {
    pub anim_index: u16,
    pub weight: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkanState {
    pub name: String,
    pub total_weight: u32,
    pub anims: Vec<SkanStateAnim>,
}

impl SkanState {
    pub const HEADER_SIZE: usize = 72;
    pub const ENTRY_SIZE: usize = 4;
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SkanTag {
    pub bones: Vec<SkanBone>,
    pub animations: Vec<SkanAnimation>,
    pub states: Vec<SkanState>,
}

impl SkanTag {
    pub const HEADER_SIZE: usize = 0x18;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() < Self::HEADER_SIZE {
            return Err(M2Error::TagParse(format!(
                "skan tag too short: {} < {}",
                data.len(),
                Self::HEADER_SIZE
            )));
        }
        let bone_count = be_u32(data, 0).unwrap() as usize;
        let anim_count = be_u32(data, 4).unwrap() as usize;
        let state_count = be_u32(data, 8).unwrap() as usize;

        let bones_end = Self::HEADER_SIZE
            .checked_add(
                bone_count
                    .checked_mul(SkanBone::SIZE)
                    .ok_or_else(|| M2Error::TagParse("skan bone count overflow".to_string()))?,
            )
            .ok_or_else(|| M2Error::TagParse("skan bones range overflow".to_string()))?;
        let ptr_table_bytes = anim_count
            .checked_add(state_count)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| M2Error::TagParse("skan pointer table overflow".to_string()))?;
        let mut pos = bones_end
            .checked_add(ptr_table_bytes)
            .ok_or_else(|| M2Error::TagParse("skan animation start overflow".to_string()))?;
        if pos > data.len() {
            return Err(M2Error::TagParse(format!(
                "skan bones/pointer table truncated: need {pos}, got {}",
                data.len()
            )));
        }

        let mut bones = Vec::with_capacity(bone_count);
        for i in 0..bone_count {
            let base = Self::HEADER_SIZE + i * SkanBone::SIZE;
            let name = String::from_utf8_lossy(until_nul(&data[base..base + 64])).into_owned();
            let bind_position = [
                be_f32(data, base + 64).unwrap(),
                be_f32(data, base + 68).unwrap(),
                be_f32(data, base + 72).unwrap(),
            ];
            let bind_rotation = [
                be_f32(data, base + 76).unwrap(),
                be_f32(data, base + 80).unwrap(),
                be_f32(data, base + 84).unwrap(),
                be_f32(data, base + 88).unwrap(),
            ];
            let parent_index = be_i32(data, base + 92).unwrap();
            bones.push(SkanBone {
                name,
                bind_position,
                bind_rotation,
                parent_index,
            });
        }

        let frame_stride = SkanFrame::stride(bone_count)
            .ok_or_else(|| M2Error::TagParse("skan frame stride overflow".to_string()))?;

        let min_anim_bytes = anim_count
            .checked_mul(SkanAnimation::HEADER_SIZE)
            .ok_or_else(|| M2Error::TagParse("skan animation header size overflow".to_string()))?;
        if min_anim_bytes > data.len() - pos {
            return Err(M2Error::TagParse(format!(
                "skan animations truncated: need at least {min_anim_bytes}, got {}",
                data.len() - pos
            )));
        }
        let mut animations = Vec::with_capacity(anim_count);
        for a in 0..anim_count {
            let hdr_end = pos
                .checked_add(SkanAnimation::HEADER_SIZE)
                .ok_or_else(|| M2Error::TagParse(format!("skan animation {a} header overflow")))?;
            if hdr_end > data.len() {
                return Err(M2Error::TagParse(format!(
                    "skan animation {a} header truncated at {pos} of {}",
                    data.len()
                )));
            }
            let name = String::from_utf8_lossy(until_nul(&data[pos..pos + 64])).into_owned();
            let frame_count = be_u16(data, pos + 0x40).unwrap();
            let flags = be_u16(data, pos + 0x42).unwrap();
            let pos_shift = be_i16(data, pos + 0x46).unwrap();
            let scale = [
                be_f32(data, pos + 0x48).unwrap(),
                be_f32(data, pos + 0x4c).unwrap(),
                be_f32(data, pos + 0x50).unwrap(),
            ];
            pos = hdr_end;

            let frames_bytes = usize::from(frame_count)
                .checked_mul(frame_stride)
                .ok_or_else(|| M2Error::TagParse(format!("skan animation {a} frames overflow")))?;
            let frames_end = pos
                .checked_add(frames_bytes)
                .ok_or_else(|| M2Error::TagParse(format!("skan animation {a} end overflow")))?;
            if frames_end > data.len() {
                return Err(M2Error::TagParse(format!(
                    "skan animation {a} frames truncated: need {frames_end}, got {}",
                    data.len()
                )));
            }

            let mut frames = Vec::with_capacity(usize::from(frame_count));
            for f in 0..usize::from(frame_count) {
                let fbase = pos + f * frame_stride;
                let header_words = std::array::from_fn(|w| be_u16(data, fbase + w * 2).unwrap());
                let mut pose_bones = Vec::with_capacity(bone_count);
                for b in 0..bone_count {
                    let bbase = fbase + SkanFrame::HEADER_SIZE + b * SkanBonePose::SIZE;
                    let position = [
                        be_i16(data, bbase).unwrap(),
                        be_i16(data, bbase + 2).unwrap(),
                        be_i16(data, bbase + 4).unwrap(),
                    ];
                    let rotation = [
                        be_i16(data, bbase + 6).unwrap(),
                        be_i16(data, bbase + 8).unwrap(),
                        be_i16(data, bbase + 10).unwrap(),
                        be_i16(data, bbase + 12).unwrap(),
                    ];
                    pose_bones.push(SkanBonePose { position, rotation });
                }
                frames.push(SkanFrame {
                    header_words,
                    bones: pose_bones,
                });
            }
            pos = frames_end;
            animations.push(SkanAnimation {
                name,
                frame_count,
                flags,
                pos_shift,
                scale,
                frames,
            });
        }

        let min_state_bytes = state_count
            .checked_mul(SkanState::HEADER_SIZE)
            .ok_or_else(|| M2Error::TagParse("skan state header size overflow".to_string()))?;
        if min_state_bytes > data.len() - pos {
            return Err(M2Error::TagParse(format!(
                "skan states truncated: need at least {min_state_bytes}, got {}",
                data.len() - pos
            )));
        }
        let mut states = Vec::with_capacity(state_count);
        for s in 0..state_count {
            let hdr_end = pos
                .checked_add(SkanState::HEADER_SIZE)
                .ok_or_else(|| M2Error::TagParse(format!("skan state {s} header overflow")))?;
            if hdr_end > data.len() {
                return Err(M2Error::TagParse(format!(
                    "skan state {s} header truncated at {pos} of {}",
                    data.len()
                )));
            }
            let name = String::from_utf8_lossy(until_nul(&data[pos..pos + 64])).into_owned();
            let list_count = be_u16(data, pos + 64).unwrap() as usize;
            let total_weight = be_u32(data, pos + 68).unwrap();
            pos = hdr_end;

            let list_bytes = list_count
                .checked_mul(SkanState::ENTRY_SIZE)
                .ok_or_else(|| M2Error::TagParse(format!("skan state {s} list size overflow")))?;
            let list_end = pos
                .checked_add(list_bytes)
                .ok_or_else(|| M2Error::TagParse(format!("skan state {s} list overflow")))?;
            if list_end > data.len() {
                return Err(M2Error::TagParse(format!(
                    "skan state {s} list truncated: need {list_end}, got {}",
                    data.len()
                )));
            }
            let mut anims = Vec::with_capacity(list_count);
            for k in 0..list_count {
                let ebase = pos + k * SkanState::ENTRY_SIZE;
                anims.push(SkanStateAnim {
                    anim_index: be_u16(data, ebase).unwrap(),
                    weight: be_u16(data, ebase + 2).unwrap(),
                });
            }
            pos = list_end;
            states.push(SkanState {
                name,
                total_weight,
                anims,
            });
        }

        Ok(Self {
            bones,
            animations,
            states,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skan_rejects_oversized_anim_and_state_counts_before_alloc() {
        let mut anim_buf = vec![0u8; SkanTag::HEADER_SIZE + 200 * 4];
        anim_buf[4..8].copy_from_slice(&200u32.to_be_bytes());
        let err = SkanTag::from_bytes(&anim_buf).expect_err("truncated anims must fail");
        assert!(err.to_string().contains("animations truncated"), "{err}");

        let mut state_buf = vec![0u8; SkanTag::HEADER_SIZE + 200 * 4];
        state_buf[8..12].copy_from_slice(&200u32.to_be_bytes());
        let err = SkanTag::from_bytes(&state_buf).expect_err("truncated states must fail");
        assert!(err.to_string().contains("states truncated"), "{err}");
    }
}
