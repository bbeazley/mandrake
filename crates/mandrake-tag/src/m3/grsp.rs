use mandrake_common::{FourCC, M2Error};

use crate::m3::jpeg::{DecodedJpeg, decode_jfif_luma, encode_jfif_luma};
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
    pub const NAME_OFFSET: usize = 36;
    pub const NAME_SIZE: usize = 64;

    pub fn decode_density_mask(&self) -> Result<Option<DecodedJpeg>, M2Error> {
        if self.mask_jfif.is_empty() {
            return Ok(None);
        }
        decode_jfif_luma(&self.mask_jfif).map(Some)
    }

    pub fn encode_density_mask_jfif(
        width: u16,
        height: u16,
        luma: &[u8],
        quality: u8,
    ) -> Result<Vec<u8>, M2Error> {
        encode_jfif_luma(width, height, luma, quality)
    }

    pub fn set_density_mask_luma(
        &mut self,
        width: u16,
        height: u16,
        luma: &[u8],
        quality: u8,
    ) -> Result<(), M2Error> {
        self.mask_jfif = Self::encode_density_mask_jfif(width, height, luma, quality)?;
        Ok(())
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
            let raw_name =
                until_nul(&data[base + GrspSlot::NAME_OFFSET..base + GrspSlot::HEADER_SIZE]);
            let mask_filename = mandrake_common::mac_roman::decode(raw_name);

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

    pub fn to_bytes(&self) -> Result<Vec<u8>, M2Error> {
        let masks_total: usize = self.slots.iter().map(|s| s.mask_jfif.len()).sum();
        let total = Self::HEADER_SIZE
            .checked_add(masks_total)
            .ok_or_else(|| M2Error::TagParse("grsp total size overflow".to_string()))?;
        let mut out = vec![0u8; Self::HEADER_SIZE];
        out.reserve(masks_total);

        let mut mask_offset = Self::HEADER_SIZE;
        for (i, slot) in self.slots.iter().enumerate() {
            let base = i * GrspSlot::HEADER_SIZE;
            let tag_bytes = slot
                .sprite_or_model_tag
                .map_or(0xffff_ffffu32.to_be_bytes(), |fcc| fcc.0);
            out[base..base + 4].copy_from_slice(&tag_bytes);

            if !slot.mask_jfif.is_empty() {
                let off_u32 = u32::try_from(mask_offset).map_err(|_| {
                    M2Error::TagParse(format!("grsp slot {i} mask offset exceeds u32"))
                })?;
                let len_u32 = u32::try_from(slot.mask_jfif.len()).map_err(|_| {
                    M2Error::TagParse(format!("grsp slot {i} mask size exceeds u32"))
                })?;
                out[base + 4..base + 8].copy_from_slice(&off_u32.to_be_bytes());
                out[base + 8..base + 12].copy_from_slice(&len_u32.to_be_bytes());
                mask_offset += slot.mask_jfif.len();
            }

            out[base + 16..base + 18].copy_from_slice(&slot.density.to_be_bytes());

            let encoded_name = mandrake_common::mac_roman::encode(&slot.mask_filename);
            let copy_len = encoded_name.len().min(GrspSlot::NAME_SIZE - 1);
            out[base + GrspSlot::NAME_OFFSET..base + GrspSlot::NAME_OFFSET + copy_len]
                .copy_from_slice(&encoded_name[..copy_len]);
        }

        for slot in &self.slots {
            if !slot.mask_jfif.is_empty() {
                out.extend_from_slice(&slot.mask_jfif);
            }
        }
        debug_assert_eq!(out.len(), total);
        Ok(out)
    }
}
