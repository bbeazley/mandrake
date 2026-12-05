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

    pub fn to_bytes(&self) -> Vec<u8> {
        let len = if self.extension.is_some() {
            Self::PATCH_SIZE
        } else {
            Self::BASE_SIZE
        };
        let mut out = Vec::with_capacity(len);
        for color in &self.colors {
            for &ch in color {
                out.extend_from_slice(&ch.to_be_bytes());
            }
        }
        for &v in &self.vectors {
            out.extend_from_slice(&v.to_be_bytes());
        }
        if let Some(ext) = self.extension {
            out.extend_from_slice(&ext.to_be_bytes());
        }
        out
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

    pub fn to_bytes(&self) -> Vec<u8> {
        let len = if self.extension.is_some() {
            Self::PATCH_SIZE
        } else {
            Self::BASE_SIZE
        };
        let mut out = Vec::with_capacity(len);
        out.extend_from_slice(&self.flags.to_be_bytes());
        for &w in &self.words {
            out.extend_from_slice(&w.to_be_bytes());
        }
        if let Some(ext) = self.extension {
            for word in ext {
                out.extend_from_slice(&word.to_be_bytes());
            }
        }
        out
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
    pub const FLAG_INVERT: u32 = 1;
    pub const FLAG_SPRITES: u32 = 2;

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

    pub fn to_bytes(&self) -> Vec<u8> {
        let len = if self.extension.is_some() {
            Self::PATCH_SIZE
        } else {
            Self::BASE_SIZE
        };
        let mut out = Vec::with_capacity(len);
        out.extend_from_slice(&self.flags.to_be_bytes());
        for &p in &self.params {
            out.extend_from_slice(&p.to_be_bytes());
        }
        if let Some(ext) = self.extension {
            out.extend_from_slice(&ext.to_be_bytes());
        }
        out
    }

    pub fn amplitude(&self) -> i16 {
        self.params[0]
    }

    pub fn radius(&self) -> i16 {
        self.params[1]
    }

    pub fn wavelength(&self) -> i16 {
        self.params[2]
    }

    pub fn speed(&self) -> i16 {
        self.params[3]
    }

    pub fn initial_distance(&self) -> i16 {
        self.params[4]
    }

    pub fn camera_shake(&self) -> i16 {
        self.params[5]
    }

    pub fn invert(&self) -> bool {
        (self.flags & Self::FLAG_INVERT) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meef_tag_accessors_match_big_endian_layout() {
        let mut raw = [0u8; MeefTag::PATCH_SIZE];
        raw[0..4].copy_from_slice(&MeefTag::FLAG_INVERT.to_be_bytes());
        raw[4..6].copy_from_slice(&205i16.to_be_bytes());
        raw[6..8].copy_from_slice(&1024i16.to_be_bytes());
        raw[8..10].copy_from_slice(&256i16.to_be_bytes());
        raw[10..12].copy_from_slice(&51i16.to_be_bytes());
        raw[12..14].copy_from_slice(&16i16.to_be_bytes());
        raw[14..16].copy_from_slice(&(-1i16).to_be_bytes());
        raw[36..40].copy_from_slice(&42u32.to_be_bytes());

        let base = MeefTag::from_bytes(&raw[..MeefTag::BASE_SIZE]).expect("parse 36B meef");
        assert!(base.invert());
        assert_eq!(base.amplitude(), 205);
        assert_eq!(base.radius(), 1024);
        assert_eq!(base.wavelength(), 256);
        assert_eq!(base.speed(), 51);
        assert_eq!(base.initial_distance(), 16);
        assert_eq!(base.camera_shake(), -1);
        assert_eq!(base.extension, None);

        let patch = MeefTag::from_bytes(&raw).expect("parse 40B meef");
        assert_eq!(patch.extension, Some(42));
    }
}
