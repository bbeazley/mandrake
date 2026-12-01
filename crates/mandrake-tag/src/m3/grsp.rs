use mandrake_common::{FourCC, M2Error};

use crate::m3::jpeg::{DecodedJpeg, decode_jfif_luma};
use crate::parse::{be_u16, be_u32, optional_fourcc, until_nul};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrspSlot {
    pub sprite_or_model_tag: Option<FourCC>,
    pub density: u16,
    pub mask_filename: String,
    pub mask_jfif: Vec<u8>,
}

impl GrspSlot {
    pub const HEADER_SIZE: usize = 100;

    pub fn decode_density_mask(&self) -> Result<Option<DecodedJpeg>, M2Error> {
        if self.mask_jfif.is_empty() {
            return Ok(None);
        }
        decode_jfif_luma(&self.mask_jfif).map(Some)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrspTag {
    pub slots: [GrspSlot; 4],
}

impl GrspTag {
    pub const HEADER_SIZE: usize = 4 * GrspSlot::HEADER_SIZE;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() < Self::HEADER_SIZE {
            return Err(M2Error::TagParse(format!(
                "grsp tag too short: {} < {}",
                data.len(),
                Self::HEADER_SIZE
            )));
        }
        let mut parsed = Vec::with_capacity(4);
        for i in 0..4 {
            let base = i * GrspSlot::HEADER_SIZE;
            let sprite_or_model_tag = optional_fourcc(data, base);
            let mask_offset = be_u32(data, base + 4).unwrap() as usize;
            let mask_size = be_u32(data, base + 8).unwrap() as usize;
            let density = be_u16(data, base + 16).unwrap();
            let raw_name = until_nul(&data[base + 18..base + GrspSlot::HEADER_SIZE]);
            let mask_filename = String::from_utf8_lossy(raw_name).into_owned();

            let mask_jfif = if mask_size > 0 {
                let end = mask_offset.checked_add(mask_size).ok_or_else(|| {
                    M2Error::TagParse(format!("grsp slot {i} mask range overflow"))
                })?;
                let slice = data.get(mask_offset..end).ok_or_else(|| {
                    M2Error::TagParse(format!(
                        "grsp slot {i} mask out of bounds: {mask_offset}..{end} of {}",
                        data.len()
                    ))
                })?;
                slice.to_vec()
            } else {
                Vec::new()
            };

            parsed.push(GrspSlot {
                sprite_or_model_tag,
                density,
                mask_filename,
                mask_jfif,
            });
        }

        let slots: [GrspSlot; 4] = parsed.try_into().expect("4 slots");
        Ok(Self { slots })
    }
}
