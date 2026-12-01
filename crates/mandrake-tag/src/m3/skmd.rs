use mandrake_common::{FourCC, M2Error};

use crate::m3::{be_f32, le_u32};
use crate::parse::{be_i16, be_u16, be_u32, optional_fourcc, until_nul};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SkmdBone {
    pub name: String,
    pub flags: u32,
    pub parent_index: i16,
    pub bind_rotation: [f32; 4],
    pub bind_position: [f32; 3],
    pub skmd_tag: Option<FourCC>,
    pub loli_tag: Option<FourCC>,
    pub lpgr_tag: Option<FourCC>,
}

impl SkmdBone {
    pub const SIZE: usize = 0xb0;
    pub const FLAG_ATTACHMENT_MASK: u32 = 0x03;
    pub const FLAG_LOCAL_LIGHT: u32 = 0x01;
    pub const FLAG_ATTACHMENT: u32 = 0x02;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkmdGroupDesc {
    pub vertex_count: u16,
    pub start_vertex: u16,
    pub data_offset: u32,
    pub data_size: u32,
}

impl SkmdGroupDesc {
    pub const SIZE: usize = 16;
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SkmdPart {
    pub name: String,
    pub texture_stack: Option<FourCC>,
    pub flags: u32,
    pub quad_count: u16,
    pub uv_count: u16,
    pub vertex_count: u16,
    pub group_count: u16,
    pub bone_count: u16,
    pub scale: f32,
    pub bones: Vec<SkmdBone>,
    pub groups: Vec<SkmdGroupDesc>,
    pub raw_data: Vec<u8>,
}

impl SkmdPart {
    pub const HEADER_SIZE: usize = 0x170;
    pub const GROUP_TABLE_OFFSET: usize = 0xb0;
    pub const MAX_GROUPS: usize = 12;
    pub const FLAG_ALPHA_TEST: u32 = 0x0001_0000;

    pub fn is_alpha_tested(&self) -> bool {
        (self.flags & Self::FLAG_ALPHA_TEST) != 0
    }

    pub fn permutation_weight(&self) -> u32 {
        (self.flags & 0xffff).max(1)
    }

    pub fn from_bytes(data: &[u8], flags: u32) -> Result<Self, M2Error> {
        if data.len() < Self::HEADER_SIZE {
            return Err(M2Error::TagParse(format!(
                "skmd part too short: {} < {}",
                data.len(),
                Self::HEADER_SIZE
            )));
        }
        let name = String::from_utf8_lossy(until_nul(&data[0..32])).into_owned();
        let texture_stack = optional_fourcc(data, 0x20);
        let quad_count = be_u16(data, 0x24).unwrap();
        let uv_count = be_u16(data, 0x26).unwrap();
        let vertex_count = be_u16(data, 0x28).unwrap();
        let group_count = be_u16(data, 0x2a).unwrap();
        if usize::from(group_count) > Self::MAX_GROUPS {
            return Err(M2Error::TagParse(format!(
                "skmd part group_count {group_count} exceeds maximum {}",
                Self::MAX_GROUPS
            )));
        }
        let bone_count = be_u16(data, 0x2c).unwrap();
        let scale = be_f32(data, 0x34).unwrap();

        let bones_bytes = usize::from(bone_count)
            .checked_mul(SkmdBone::SIZE)
            .ok_or_else(|| M2Error::TagParse("skmd bones size overflow".to_string()))?;
        let bones_end = Self::HEADER_SIZE
            .checked_add(bones_bytes)
            .ok_or_else(|| M2Error::TagParse("skmd bones range overflow".to_string()))?;
        if bones_end > data.len() {
            return Err(M2Error::TagParse(format!(
                "skmd part bones truncated: need {bones_end}, got {}",
                data.len()
            )));
        }

        let mut bones = Vec::with_capacity(usize::from(bone_count));
        for i in 0..usize::from(bone_count) {
            let base = Self::HEADER_SIZE + i * SkmdBone::SIZE;
            let bone_name = String::from_utf8_lossy(until_nul(&data[base..base + 64])).into_owned();
            let bone_flags = be_u32(data, base + 64).unwrap();
            let parent_index = be_i16(data, base + 68).unwrap();
            let bind_rotation = [
                be_f32(data, base + 0x48).unwrap(),
                be_f32(data, base + 0x4c).unwrap(),
                be_f32(data, base + 0x50).unwrap(),
                be_f32(data, base + 0x54).unwrap(),
            ];
            let bind_position = [
                be_f32(data, base + 0x58).unwrap(),
                be_f32(data, base + 0x5c).unwrap(),
                be_f32(data, base + 0x60).unwrap(),
            ];
            let attach_kind = bone_flags & SkmdBone::FLAG_ATTACHMENT_MASK;
            let skmd_tag = if attach_kind == 0 {
                optional_fourcc(data, base + 0x74)
            } else {
                None
            };
            let loli_tag = if attach_kind == SkmdBone::FLAG_LOCAL_LIGHT {
                optional_fourcc(data, base + 0x74)
            } else {
                None
            };
            let lpgr_tag = if attach_kind == SkmdBone::FLAG_ATTACHMENT {
                optional_fourcc(data, base + 0x74)
            } else {
                None
            };
            bones.push(SkmdBone {
                name: bone_name,
                flags: bone_flags,
                parent_index,
                bind_rotation,
                bind_position,
                skmd_tag,
                loli_tag,
                lpgr_tag,
            });
        }

        let mut groups = Vec::new();
        for g in 0..Self::MAX_GROUPS {
            let base = Self::GROUP_TABLE_OFFSET + g * SkmdGroupDesc::SIZE;
            let g_verts = be_u16(data, base).unwrap();
            let g_start = be_u16(data, base + 2).unwrap();
            // The group data offset is stored in little-endian unlike the surrounding big-endian fields.
            let g_off = le_u32(data, base + 4).unwrap();
            let g_size = be_u32(data, base + 8).unwrap();
            if g_size == 0 && g_verts == 0 {
                continue;
            }
            groups.push(SkmdGroupDesc {
                vertex_count: g_verts,
                start_vertex: g_start,
                data_offset: g_off,
                data_size: g_size,
            });
        }

        Ok(Self {
            name,
            texture_stack,
            flags,
            quad_count,
            uv_count,
            vertex_count,
            group_count,
            bone_count,
            scale,
            bones,
            groups,
            raw_data: data.to_vec(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SkmdTag {
    pub skan_tag: Option<FourCC>,
    pub parts: Vec<SkmdPart>,
}

impl SkmdTag {
    pub const HEADER_SIZE: usize = 0x110;
    pub const MAX_PARTS: usize = 16;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() < Self::HEADER_SIZE {
            return Err(M2Error::TagParse(format!(
                "skmd tag too short: {} < {}",
                data.len(),
                Self::HEADER_SIZE
            )));
        }
        let skan_tag = optional_fourcc(data, 0);
        let part_count = be_u16(data, 8).unwrap() as usize;
        if part_count > Self::MAX_PARTS {
            return Err(M2Error::TagParse(format!(
                "skmd part_count {part_count} exceeds maximum {}",
                Self::MAX_PARTS
            )));
        }

        let mut parts = Vec::with_capacity(part_count);
        for i in 0..part_count {
            let desc = 0x0c + i * 16;
            let offset = be_u32(data, desc).unwrap() as usize;
            let size = be_u32(data, desc + 4).unwrap() as usize;
            let flags = be_u32(data, desc + 8).unwrap();
            let end = offset
                .checked_add(size)
                .ok_or_else(|| M2Error::TagParse(format!("skmd part {i} range overflow")))?;
            let slice = data.get(offset..end).ok_or_else(|| {
                M2Error::TagParse(format!(
                    "skmd part {i} out of bounds: {offset}..{end} of {}",
                    data.len()
                ))
            })?;
            parts.push(SkmdPart::from_bytes(slice, flags)?);
        }

        Ok(Self { skan_tag, parts })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skmd_part_rejects_group_count_over_max() {
        let mut raw = vec![0u8; SkmdPart::HEADER_SIZE];
        raw[0x2a..0x2c].copy_from_slice(&((SkmdPart::MAX_GROUPS + 1) as u16).to_be_bytes());
        assert!(SkmdPart::from_bytes(&raw, 0).is_err());
    }
}
