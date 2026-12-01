use std::ops::{Deref, DerefMut};

use mandrake_common::{FourCC, M2Error};

use crate::mesh::{MarkerEntry, MarkerPaletteEntry, MeshTag};
use crate::parse::{be_i16, be_i32, be_u32, optional_fourcc};

pub const M3_MARKER_TYPE_PROJECTILE: i16 = 9;
pub const M3_MARKER_TYPE_LOCAL_PROJ_GROUP: i16 = 10;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3MeshHeader {
    pub terrain_txst: Option<FourCC>,
    pub media_tag: Option<FourCC>,
    pub global_lighting_tag: Option<FourCC>,
    pub flags: u32,
    pub weather_tag: Option<FourCC>,
    pub starting_locations: i32,
    pub edge_margins: [i16; 4],
    pub ambient_sound_tag: Option<FourCC>,
    pub string_list_tag: Option<FourCC>,
    pub overhead_map_tag: Option<FourCC>,
    pub map_art_tag: Option<FourCC>,
    pub next_mesh: Option<FourCC>,
    pub narration_audio: Option<FourCC>,
    pub journal_text_tag: Option<FourCC>,
    pub wind_tag: Option<FourCC>,
    pub hints_stli: Option<FourCC>,
    pub detail_txst: Option<FourCC>,
    pub ground_sprites_tag: Option<FourCC>,
    pub level_picture_256: Option<FourCC>,
    pub briefing_map_x: i32,
    pub briefing_map_y: i32,
    pub briefing_zoom_duration_fp: i32,
    pub campaign_flags: u32,
    pub victory_jpeg: Option<FourCC>,
    pub defeat_jpeg: Option<FourCC>,
    pub victory_text: Option<FourCC>,
    pub defeat_text: Option<FourCC>,
    pub victory_audio: Option<FourCC>,
    pub defeat_audio: Option<FourCC>,
    pub pre_briefing_cutscenes: [Option<FourCC>; 2],
    pub post_briefing_cutscene: Option<FourCC>,
}

fn optional_cutscene_fourcc(data: &[u8], offset: usize) -> Option<FourCC> {
    optional_fourcc(data, offset).filter(|id| id.0 != *b"____")
}

impl M3MeshHeader {
    pub const HEADER_SIZE: usize = 0x400;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() < Self::HEADER_SIZE {
            return Err(M2Error::TagParse(format!(
                "M3 mesh too short: {} < {}",
                data.len(),
                Self::HEADER_SIZE
            )));
        }
        Ok(Self {
            terrain_txst: optional_fourcc(data, 0x00),
            media_tag: optional_fourcc(data, 0x04),
            global_lighting_tag: optional_fourcc(data, 0x44),
            flags: be_u32(data, 0x4c).unwrap(),
            weather_tag: optional_fourcc(data, 0x50),
            starting_locations: be_i32(data, 0x54).unwrap(),
            edge_margins: [
                be_i16(data, 0x74).unwrap(),
                be_i16(data, 0x76).unwrap(),
                be_i16(data, 0x78).unwrap(),
                be_i16(data, 0x7a).unwrap(),
            ],
            ambient_sound_tag: optional_fourcc(data, 0x7c),
            string_list_tag: optional_fourcc(data, 0x8c),
            overhead_map_tag: optional_fourcc(data, 0x94),
            map_art_tag: optional_fourcc(data, 0x98),
            next_mesh: optional_fourcc(data, 0x9c),
            narration_audio: optional_fourcc(data, 0xa0),
            journal_text_tag: optional_fourcc(data, 0xb0),
            wind_tag: optional_fourcc(data, 0xe4),
            hints_stli: optional_fourcc(data, 0x1ec),
            detail_txst: optional_fourcc(data, 0x204),
            ground_sprites_tag: optional_fourcc(data, 0x20c),
            level_picture_256: optional_fourcc(data, 0x210),
            briefing_map_x: be_i32(data, 0x218).unwrap(),
            briefing_map_y: be_i32(data, 0x21c).unwrap(),
            briefing_zoom_duration_fp: be_i32(data, 0x220).unwrap(),
            campaign_flags: be_u32(data, 0x224).unwrap(),
            victory_jpeg: optional_fourcc(data, 0x228),
            defeat_jpeg: optional_fourcc(data, 0x22c),
            victory_text: optional_fourcc(data, 0x230),
            defeat_text: optional_fourcc(data, 0x234),
            victory_audio: optional_fourcc(data, 0x238),
            defeat_audio: optional_fourcc(data, 0x23c),
            pre_briefing_cutscenes: [
                optional_cutscene_fourcc(data, 0x244),
                optional_cutscene_fourcc(data, 0x248),
            ],
            post_briefing_cutscene: optional_cutscene_fourcc(data, 0x24c),
        })
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct M3MeshTag {
    pub mesh: MeshTag,
    pub header: M3MeshHeader,
}

impl Deref for M3MeshTag {
    type Target = M3MeshHeader;

    fn deref(&self) -> &Self::Target {
        &self.header
    }
}

impl DerefMut for M3MeshTag {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.header
    }
}

impl M3MeshTag {
    pub const HEADER_SIZE: usize = M3MeshHeader::HEADER_SIZE;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        let header = M3MeshHeader::from_bytes(data)?;
        let mesh = MeshTag::from_bytes(data)?;
        Ok(Self { mesh, header })
    }

    pub fn projectile_palettes(&self) -> impl Iterator<Item = &MarkerPaletteEntry> {
        self.mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == M3_MARKER_TYPE_PROJECTILE)
    }

    pub fn local_proj_group_palettes(&self) -> impl Iterator<Item = &MarkerPaletteEntry> {
        self.mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == M3_MARKER_TYPE_LOCAL_PROJ_GROUP)
    }

    pub fn projectile_markers(&self) -> impl Iterator<Item = &MarkerEntry> {
        self.mesh
            .markers
            .iter()
            .filter(|m| m.marker_type == M3_MARKER_TYPE_PROJECTILE)
    }

    pub fn local_proj_group_markers(&self) -> impl Iterator<Item = &MarkerEntry> {
        self.mesh
            .markers
            .iter()
            .filter(|m| m.marker_type == M3_MARKER_TYPE_LOCAL_PROJ_GROUP)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3UnitTag {
    pub monster_tag: FourCC,
    pub flags_or_version: u32,
    pub portrait_txst: Option<FourCC>,
    pub primary_color: Option<[u8; 3]>,
    pub secondary_color: Option<[u8; 3]>,
}

impl M3UnitTag {
    pub const SIZE: usize = 128;

    fn read_rgb16(data: &[u8], off: usize) -> Option<[u8; 3]> {
        let r = u16::from_be_bytes([data[off], data[off + 1]]);
        let g = u16::from_be_bytes([data[off + 2], data[off + 3]]);
        let b = u16::from_be_bytes([data[off + 4], data[off + 5]]);
        if (r == 0xffff && g == 0 && b == 0) || (r == 0 && g == 0 && b == 0) {
            return None;
        }
        Some([(r >> 8) as u8, (g >> 8) as u8, (b >> 8) as u8])
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() != Self::SIZE {
            return Err(M2Error::TagParse(format!(
                "M3 unit v2 unexpected size: {} (expected {})",
                data.len(),
                Self::SIZE
            )));
        }
        let monster_tag = FourCC::new([data[0], data[1], data[2], data[3]]);
        let flags_or_version = be_u32(data, 4).unwrap();
        let portrait_txst = optional_fourcc(data, 8);
        let primary_color = Self::read_rgb16(data, 0x10);
        let secondary_color = Self::read_rgb16(data, 0x18);
        Ok(Self {
            monster_tag,
            flags_or_version,
            portrait_txst,
            primary_color,
            secondary_color,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3SceneryTag {
    pub flags: u32,
    pub sound_or_core_tag: Option<FourCC>,
    pub object_tag: Option<FourCC>,
    pub destroyed_projectile_group: Option<FourCC>,
    pub sequence_index: i16,
    pub destroyed_sequence_index: i16,
    pub intact_skmd: Option<FourCC>,
    pub destroyed_skmd: Option<FourCC>,
}

impl M3SceneryTag {
    pub const SIZE: usize = 128;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() != Self::SIZE {
            return Err(M2Error::TagParse(format!(
                "M3 scen v2 unexpected size: {} (expected {})",
                data.len(),
                Self::SIZE
            )));
        }
        Ok(Self {
            flags: be_u32(data, 0).unwrap(),
            sound_or_core_tag: optional_fourcc(data, 0x04),
            object_tag: optional_fourcc(data, 0x08),
            destroyed_projectile_group: optional_fourcc(data, 0x1c),
            sequence_index: be_i16(data, 0x28).unwrap(),
            destroyed_sequence_index: be_i16(data, 0x2a).unwrap(),
            intact_skmd: optional_fourcc(data, 0x38),
            destroyed_skmd: optional_fourcc(data, 0x3c),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3ProjectileTag {
    pub id: FourCC,
    pub flags: u32,
    pub skmd_tag: Option<FourCC>,
    pub detonation_group: Option<FourCC>,
    pub contrail_or_sprite_tag: Option<FourCC>,
    pub object_tag: Option<FourCC>,
    pub lightning_tag: Option<FourCC>,
    pub flight_sound: Option<FourCC>,
    pub rebound_sound: Option<FourCC>,
    pub secondary_projectile: Option<FourCC>,
    pub secondary_group: Option<FourCC>,
    pub texture_stack: Option<FourCC>,
    pub local_proj_group: Option<FourCC>,
}

impl M3ProjectileTag {
    pub const SIZE: usize = 256;

    pub fn from_bytes(id: FourCC, data: &[u8]) -> Result<Self, M2Error> {
        if data.len() != Self::SIZE {
            return Err(M2Error::TagParse(format!(
                "M3 proj v2 unexpected size: {} (expected {})",
                data.len(),
                Self::SIZE
            )));
        }
        Ok(Self {
            id,
            flags: be_u32(data, 0).unwrap(),
            skmd_tag: optional_fourcc(data, 0x04),
            detonation_group: optional_fourcc(data, 0x10),
            contrail_or_sprite_tag: optional_fourcc(data, 0x14),
            object_tag: optional_fourcc(data, 0x1c),
            lightning_tag: optional_fourcc(data, 0x34),
            flight_sound: optional_fourcc(data, 0x3c),
            rebound_sound: optional_fourcc(data, 0x40),
            secondary_projectile: optional_fourcc(data, 0x5c),
            secondary_group: optional_fourcc(data, 0x60),
            texture_stack: optional_fourcc(data, 0x80),
            local_proj_group: optional_fourcc(data, 0x88),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3MonsterVisuals {
    pub flags: u32,
    pub skmd_tag: Option<FourCC>,
    pub object_tag: Option<FourCC>,
}

impl M3MonsterVisuals {
    pub const SIZE: usize = 1024;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() != Self::SIZE {
            return Err(M2Error::TagParse(format!(
                "M3 mons unexpected size: {} (expected {})",
                data.len(),
                Self::SIZE
            )));
        }
        Ok(Self {
            flags: be_u32(data, 0).unwrap(),
            skmd_tag: optional_fourcc(data, 0x04),
            object_tag: optional_fourcc(data, 0x84),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3LpgrTag {
    pub flags: u32,
    pub sprite_tag: Option<FourCC>,
    pub physics_tag: Option<FourCC>,
    pub scale: i16,
    pub scale_delta: i16,
    pub target_count: i16,
    pub lifespan_ticks: i32,
    pub initial_radius: i32,
    pub next_lpgr_tag: Option<FourCC>,
    pub local_light_tag: Option<FourCC>,
}

impl M3LpgrTag {
    pub const SIZE: usize = 128;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() < Self::SIZE {
            return Err(M2Error::TagParse(format!(
                "M3 lpgr too short: {} < {}",
                data.len(),
                Self::SIZE
            )));
        }
        Ok(Self {
            flags: be_u32(data, 0).unwrap(),
            sprite_tag: optional_fourcc(data, 0x04),
            physics_tag: optional_fourcc(data, 0x08),
            scale: be_i16(data, 0x10).unwrap(),
            scale_delta: be_i16(data, 0x12).unwrap(),
            target_count: be_i16(data, 0x18).unwrap(),
            lifespan_ticks: be_i32(data, 0x24).unwrap(),
            initial_radius: be_i32(data, 0x2c).unwrap(),
            next_lpgr_tag: optional_fourcc(data, 0x50),
            local_light_tag: optional_fourcc(data, 0x54),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m3_mesh_header_parses_flags_and_starting_locations() {
        let mut raw = vec![0u8; M3MeshHeader::HEADER_SIZE];
        raw[0x00..0x04].copy_from_slice(b"terr");
        raw[0x4c..0x50].copy_from_slice(&0x1234_5678u32.to_be_bytes());
        raw[0x54..0x58].copy_from_slice(&4i32.to_be_bytes());
        raw[0x74..0x76].copy_from_slice(&8i16.to_be_bytes());
        raw[0x76..0x78].copy_from_slice(&10i16.to_be_bytes());
        raw[0x78..0x7a].copy_from_slice(&12i16.to_be_bytes());
        raw[0x7a..0x7c].copy_from_slice(&14i16.to_be_bytes());
        raw[0x228..0x22c].copy_from_slice(b"vpic");
        raw[0x244..0x248].copy_from_slice(b"act2");
        raw[0x248..0x24c].copy_from_slice(b"____");
        raw[0x24c..0x250].copy_from_slice(b"cx04");
        let hdr = M3MeshHeader::from_bytes(&raw).expect("parse header");
        assert_eq!(hdr.terrain_txst, Some(FourCC(*b"terr")));
        assert_eq!(hdr.flags, 0x1234_5678);
        assert_eq!(hdr.starting_locations, 4);
        assert_eq!(hdr.edge_margins, [8, 10, 12, 14]);
        assert_eq!(hdr.victory_jpeg, Some(FourCC(*b"vpic")));
        assert_eq!(hdr.pre_briefing_cutscenes, [Some(FourCC(*b"act2")), None]);
        assert_eq!(hdr.post_briefing_cutscene, Some(FourCC(*b"cx04")));
    }
}
