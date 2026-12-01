use mandrake_common::M2Error;

use crate::parse::{be_i16, be_i32, be_u16, be_u32};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GlliTag {
    pub colors: [[u16; 4]; 4],
    pub vectors: [i32; 6],
    pub extension: Option<u32>,
}

impl GlliTag {
    pub const BASE_SIZE: usize = 56;
    pub const PATCH_SIZE: usize = 60;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() != Self::BASE_SIZE && data.len() != Self::PATCH_SIZE {
            return Err(M2Error::TagParse(format!(
                "glli tag unexpected size: {} bytes (expected 56 or 60)",
                data.len()
            )));
        }
        let colors =
            std::array::from_fn(|c| std::array::from_fn(|i| be_u16(data, c * 8 + i * 2).unwrap()));
        let vectors = std::array::from_fn(|i| be_i32(data, 0x20 + i * 4).unwrap());
        let extension = (data.len() == Self::PATCH_SIZE).then(|| be_u32(data, 0x38).unwrap());
        Ok(Self {
            colors,
            vectors,
            extension,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoliTag {
    pub flags: u32,
    pub words: [u16; 22],
    pub extension: Option<[u32; 3]>,
}

impl LoliTag {
    pub const BASE_SIZE: usize = 48;
    pub const PATCH_SIZE: usize = 60;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() != Self::BASE_SIZE && data.len() != Self::PATCH_SIZE {
            return Err(M2Error::TagParse(format!(
                "loli tag unexpected size: {} bytes (expected 48 or 60)",
                data.len()
            )));
        }
        let flags = be_u32(data, 0).unwrap();
        let words = std::array::from_fn(|i| be_u16(data, 4 + i * 2).unwrap());
        let extension = (data.len() == Self::PATCH_SIZE)
            .then(|| std::array::from_fn(|i| be_u32(data, 0x30 + i * 4).unwrap()));
        Ok(Self {
            flags,
            words,
            extension,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MeefTag {
    pub flags: u32,
    pub params: [i16; 16],
    pub extension: Option<u32>,
}

impl MeefTag {
    pub const BASE_SIZE: usize = 36;
    pub const PATCH_SIZE: usize = 40;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() != Self::BASE_SIZE && data.len() != Self::PATCH_SIZE {
            return Err(M2Error::TagParse(format!(
                "meef tag unexpected size: {} bytes (expected 36 or 40)",
                data.len()
            )));
        }
        let flags = be_u32(data, 0).unwrap();
        let params = std::array::from_fn(|i| be_i16(data, 4 + i * 2).unwrap());
        let extension = (data.len() == Self::PATCH_SIZE).then(|| be_u32(data, 0x24).unwrap());
        Ok(Self {
            flags,
            params,
            extension,
        })
    }
}
