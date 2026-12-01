use mandrake_common::M2Error;

use crate::m3::jpeg::{decode_jfif_luma, decode_jfif_rgb, decode_jfif_rgba};
use crate::parse::{be_u16, be_u32};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum TxstFormat {
    Raw8,
    Jpeg8,
    RawRgb24,
    JpegRgb,
    RawRgba32,
    JpegRgba,
    Unknown(u16),
}

impl TxstFormat {
    pub fn from_raw(raw: u16) -> Self {
        match raw {
            0x0100 => Self::Raw8,
            0x0101 => Self::Jpeg8,
            0x0300 => Self::RawRgb24,
            0x0301 => Self::JpegRgb,
            0x0400 => Self::RawRgba32,
            0x0401 => Self::JpegRgba,
            other => Self::Unknown(other),
        }
    }

    pub fn to_raw(self) -> u16 {
        match self {
            Self::Raw8 => 0x0100,
            Self::Jpeg8 => 0x0101,
            Self::RawRgb24 => 0x0300,
            Self::JpegRgb => 0x0301,
            Self::RawRgba32 => 0x0400,
            Self::JpegRgba => 0x0401,
            Self::Unknown(v) => v,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxstTexture {
    pub format: TxstFormat,
    pub flags: u16,
    pub width: u16,
    pub height: u16,
    pub metadata: [u32; 3],
    pub data: Vec<u8>,
}

impl TxstTexture {
    pub const HEADER_SIZE: usize = 28;
    pub const MAX_DIMENSION: u16 = 4096;
    pub const MAX_DECODED_BYTES: usize = 64 * 1024 * 1024;

    fn checked_pixel_count(&self) -> Result<usize, M2Error> {
        if self.width > Self::MAX_DIMENSION || self.height > Self::MAX_DIMENSION {
            return Err(M2Error::TagParse(format!(
                "txst dimensions {}x{} exceed maximum {}x{}",
                self.width,
                self.height,
                Self::MAX_DIMENSION,
                Self::MAX_DIMENSION
            )));
        }
        let pixel_count = usize::from(self.width)
            .checked_mul(usize::from(self.height))
            .ok_or_else(|| M2Error::TagParse("txst pixel count overflow".to_string()))?;
        let rgba_bytes = pixel_count
            .checked_mul(4)
            .ok_or_else(|| M2Error::TagParse("txst rgba byte size overflow".to_string()))?;
        if rgba_bytes > Self::MAX_DECODED_BYTES {
            return Err(M2Error::TagParse(format!(
                "txst decoded size {rgba_bytes} exceeds cap {}",
                Self::MAX_DECODED_BYTES
            )));
        }
        Ok(pixel_count)
    }

    pub fn decode_luma(&self) -> Result<Vec<u8>, M2Error> {
        let pixel_count = self.checked_pixel_count()?;
        match self.format {
            TxstFormat::Raw8 => {
                if self.data.len() < pixel_count {
                    return Err(M2Error::TagParse(format!(
                        "txst Raw8 payload too short: {} < {}",
                        self.data.len(),
                        pixel_count
                    )));
                }
                Ok(self.data[..pixel_count].to_vec())
            }
            TxstFormat::Jpeg8 => {
                let decoded = decode_jfif_luma(&self.data)?;
                if decoded.width != self.width
                    || decoded.height != self.height
                    || decoded.pixels.len() != pixel_count
                {
                    return Err(M2Error::TagParse(format!(
                        "txst Jpeg8 size mismatch: decoded {}x{} != {}x{}",
                        decoded.width, decoded.height, self.width, self.height
                    )));
                }
                Ok(decoded.pixels)
            }
            TxstFormat::RawRgb24 => {
                let expected = pixel_count
                    .checked_mul(3)
                    .ok_or_else(|| M2Error::TagParse("txst RawRgb24 size overflow".to_string()))?;
                if self.data.len() < expected {
                    return Err(M2Error::TagParse(format!(
                        "txst RawRgb24 payload too short: {} < {}",
                        self.data.len(),
                        expected
                    )));
                }
                let mut luma = Vec::with_capacity(pixel_count);
                for px in self.data[..expected].as_chunks::<3>().0 {
                    luma.push(px[0]);
                }
                Ok(luma)
            }
            TxstFormat::JpegRgb => {
                let expected = pixel_count
                    .checked_mul(3)
                    .ok_or_else(|| M2Error::TagParse("txst JpegRgb size overflow".to_string()))?;
                let decoded = decode_jfif_rgb(&self.data)?;
                if decoded.width != self.width
                    || decoded.height != self.height
                    || decoded.pixels.len() != expected
                {
                    return Err(M2Error::TagParse(format!(
                        "txst JpegRgb size mismatch: decoded {}x{} != {}x{}",
                        decoded.width, decoded.height, self.width, self.height
                    )));
                }
                let mut luma = Vec::with_capacity(pixel_count);
                for px in decoded.pixels.as_chunks::<3>().0 {
                    luma.push(px[0]);
                }
                Ok(luma)
            }
            TxstFormat::RawRgba32 => {
                let expected = pixel_count
                    .checked_mul(4)
                    .ok_or_else(|| M2Error::TagParse("txst RawRgba32 size overflow".to_string()))?;
                if self.data.len() < expected {
                    return Err(M2Error::TagParse(format!(
                        "txst RawRgba32 payload too short: {} < {}",
                        self.data.len(),
                        expected
                    )));
                }
                let mut luma = Vec::with_capacity(pixel_count);
                for px in self.data[..expected].as_chunks::<4>().0 {
                    luma.push(px[0]);
                }
                Ok(luma)
            }
            TxstFormat::JpegRgba => {
                let rgba = self.decode_rgba()?;
                let mut luma = Vec::with_capacity(pixel_count);
                for px in rgba.as_chunks::<4>().0 {
                    luma.push(px[0]);
                }
                Ok(luma)
            }
            TxstFormat::Unknown(raw) => Err(M2Error::TagParse(format!(
                "unsupported txst format {raw:#06x}"
            ))),
        }
    }

    pub fn decode_rgba(&self) -> Result<Vec<u8>, M2Error> {
        let pixel_count = self.checked_pixel_count()?;
        let rgba_bytes = pixel_count
            .checked_mul(4)
            .ok_or_else(|| M2Error::TagParse("txst rgba byte size overflow".to_string()))?;
        match self.format {
            TxstFormat::Raw8 => {
                if self.data.len() < pixel_count {
                    return Err(M2Error::TagParse(format!(
                        "txst Raw8 payload too short: {} < {}",
                        self.data.len(),
                        pixel_count
                    )));
                }
                let mut rgba = Vec::with_capacity(rgba_bytes);
                for &g in &self.data[..pixel_count] {
                    rgba.extend_from_slice(&[g, g, g, 0xff]);
                }
                Ok(rgba)
            }
            TxstFormat::Jpeg8 => {
                let decoded = decode_jfif_luma(&self.data)?;
                if decoded.width != self.width
                    || decoded.height != self.height
                    || decoded.pixels.len() != pixel_count
                {
                    return Err(M2Error::TagParse(format!(
                        "txst Jpeg8 size mismatch: decoded {}x{} != {}x{}",
                        decoded.width, decoded.height, self.width, self.height
                    )));
                }
                let mut rgba = Vec::with_capacity(rgba_bytes);
                for &g in &decoded.pixels {
                    rgba.extend_from_slice(&[g, g, g, 0xff]);
                }
                Ok(rgba)
            }
            TxstFormat::RawRgb24 => {
                let expected = pixel_count
                    .checked_mul(3)
                    .ok_or_else(|| M2Error::TagParse("txst RawRgb24 size overflow".to_string()))?;
                if self.data.len() < expected {
                    return Err(M2Error::TagParse(format!(
                        "txst RawRgb24 payload too short: {} < {}",
                        self.data.len(),
                        expected
                    )));
                }
                let mut rgba = Vec::with_capacity(rgba_bytes);
                for px in self.data[..expected].as_chunks::<3>().0 {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 0xff]);
                }
                Ok(rgba)
            }
            TxstFormat::JpegRgb => {
                let decoded = decode_jfif_rgba(&self.data)?;
                if decoded.width != self.width
                    || decoded.height != self.height
                    || decoded.pixels.len() != rgba_bytes
                {
                    return Err(M2Error::TagParse(format!(
                        "txst JpegRgb size mismatch: decoded {}x{} != {}x{}",
                        decoded.width, decoded.height, self.width, self.height
                    )));
                }
                Ok(decoded.pixels)
            }
            TxstFormat::RawRgba32 => {
                if self.data.len() < rgba_bytes {
                    return Err(M2Error::TagParse(format!(
                        "txst RawRgba32 payload too short: {} < {}",
                        self.data.len(),
                        rgba_bytes
                    )));
                }
                Ok(self.data[..rgba_bytes].to_vec())
            }
            TxstFormat::JpegRgba => {
                // Format 0x0401 stores a 24-bit big-endian RGB JFIF byte length, followed by the
                // RGB JFIF stream and then a separate greyscale JFIF stream for alpha.
                if self.data.len() < 3 {
                    return Err(M2Error::TagParse(
                        "txst JpegRgba payload too short for length prefix".to_string(),
                    ));
                }
                let rgb_len = ((self.data[0] as usize) << 16)
                    | ((self.data[1] as usize) << 8)
                    | (self.data[2] as usize);
                let alpha_start = 3usize.checked_add(rgb_len).ok_or_else(|| {
                    M2Error::TagParse("txst JpegRgba length overflow".to_string())
                })?;
                if alpha_start >= self.data.len() {
                    return Err(M2Error::TagParse(format!(
                        "txst JpegRgba RGB slice out of bounds: {rgb_len} in {}",
                        self.data.len()
                    )));
                }
                let rgb_expected = pixel_count
                    .checked_mul(3)
                    .ok_or_else(|| M2Error::TagParse("txst JpegRgba size overflow".to_string()))?;
                let rgb = decode_jfif_rgb(&self.data[3..alpha_start])?;
                let alpha = decode_jfif_luma(&self.data[alpha_start..])?;
                if rgb.width != self.width
                    || rgb.height != self.height
                    || rgb.pixels.len() != rgb_expected
                    || alpha.width != self.width
                    || alpha.height != self.height
                    || alpha.pixels.len() != pixel_count
                {
                    return Err(M2Error::TagParse(format!(
                        "txst JpegRgba size mismatch: rgb={}x{} alpha={}x{} expected={}x{}",
                        rgb.width, rgb.height, alpha.width, alpha.height, self.width, self.height
                    )));
                }
                let mut rgba = Vec::with_capacity(rgba_bytes);
                for (px, &a) in rgb.pixels.as_chunks::<3>().0.iter().zip(&alpha.pixels) {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], a]);
                }
                Ok(rgba)
            }
            TxstFormat::Unknown(raw) => Err(M2Error::TagParse(format!(
                "unsupported txst format {raw:#06x}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxstStack {
    pub flags: u16,
    pub textures: Vec<TxstTexture>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxstTag {
    pub stacks: Vec<TxstStack>,
}

impl TxstTag {
    pub const STACK_REF_SIZE: usize = 12;

    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        let stack_count = be_u16(data, 0)
            .ok_or_else(|| M2Error::TagParse(format!("txst tag too short: {} bytes", data.len())))?
            as usize;
        let table_end = 4usize
            .checked_add(
                stack_count
                    .checked_mul(Self::STACK_REF_SIZE)
                    .ok_or_else(|| M2Error::TagParse("txst stack table overflow".to_string()))?,
            )
            .ok_or_else(|| M2Error::TagParse("txst stack table overflow".to_string()))?;
        if table_end > data.len() {
            return Err(M2Error::TagParse(format!(
                "txst stack table truncated: need {table_end}, got {}",
                data.len()
            )));
        }

        let max_total_bytes = data.len().saturating_mul(2);
        let mut total_accounted_bytes = 0usize;
        let mut stacks = Vec::with_capacity(stack_count);
        for i in 0..stack_count {
            let ref_off = 4 + i * Self::STACK_REF_SIZE;
            let offset = be_u32(data, ref_off).unwrap() as usize;
            let size = be_u32(data, ref_off + 4).unwrap() as usize;
            let flags = be_u16(data, ref_off + 10).unwrap();
            let end = offset
                .checked_add(size)
                .ok_or_else(|| M2Error::TagParse(format!("txst stack {i} range overflow")))?;
            let stack_bytes = data.get(offset..end).ok_or_else(|| {
                M2Error::TagParse(format!(
                    "txst stack {i} out of bounds: {offset}..{end} of {}",
                    data.len()
                ))
            })?;

            let tex_count = be_u16(stack_bytes, 0)
                .ok_or_else(|| M2Error::TagParse(format!("txst stack {i} header truncated")))?
                as usize;
            let tex_headers_end = 4usize
                .checked_add(
                    tex_count
                        .checked_mul(TxstTexture::HEADER_SIZE)
                        .ok_or_else(|| M2Error::TagParse("txst tex header overflow".to_string()))?,
                )
                .ok_or_else(|| M2Error::TagParse("txst tex header overflow".to_string()))?;
            if tex_headers_end > stack_bytes.len() {
                return Err(M2Error::TagParse(format!(
                    "txst stack {i} headers truncated: need {tex_headers_end}, got {}",
                    stack_bytes.len()
                )));
            }

            let mut textures = Vec::with_capacity(tex_count);
            for j in 0..tex_count {
                let h = 4 + j * TxstTexture::HEADER_SIZE;
                let data_offset = be_u32(stack_bytes, h).unwrap() as usize;
                let data_size = be_u32(stack_bytes, h + 4).unwrap() as usize;
                let format = TxstFormat::from_raw(be_u16(stack_bytes, h + 8).unwrap());
                let tex_flags = be_u16(stack_bytes, h + 10).unwrap();
                let width = be_u16(stack_bytes, h + 12).unwrap();
                let height = be_u16(stack_bytes, h + 14).unwrap();
                let metadata = [
                    be_u32(stack_bytes, h + 16).unwrap(),
                    be_u32(stack_bytes, h + 20).unwrap(),
                    be_u32(stack_bytes, h + 24).unwrap(),
                ];
                let tex_end = data_offset.checked_add(data_size).ok_or_else(|| {
                    M2Error::TagParse(format!("txst stack {i} tex {j} range overflow"))
                })?;
                let payload = stack_bytes.get(data_offset..tex_end).ok_or_else(|| {
                    M2Error::TagParse(format!(
                        "txst stack {i} tex {j} out of bounds: {data_offset}..{tex_end} of {}",
                        stack_bytes.len()
                    ))
                })?;
                total_accounted_bytes = total_accounted_bytes
                    .checked_add(TxstTexture::HEADER_SIZE)
                    .and_then(|n| n.checked_add(payload.len()))
                    .ok_or_else(|| {
                        M2Error::TagParse("txst total payload size overflow".to_string())
                    })?;
                if total_accounted_bytes > max_total_bytes {
                    return Err(M2Error::TagParse(format!(
                        "txst aliased payload bytes {total_accounted_bytes} exceed cap {max_total_bytes}"
                    )));
                }
                textures.push(TxstTexture {
                    format,
                    flags: tex_flags,
                    width,
                    height,
                    metadata,
                    data: payload.to_vec(),
                });
            }
            stacks.push(TxstStack { flags, textures });
        }

        Ok(Self { stacks })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn txst_rejects_offset_aliasing_oom_bomb() {
        let stack_count = 64u16;
        let tex_count = 16u16;
        let payload_len = 256u32;
        let stack_off = 4 + usize::from(stack_count) * TxstTag::STACK_REF_SIZE;
        let tex_data_off = 4 + usize::from(tex_count) * TxstTexture::HEADER_SIZE;
        let stack_size = tex_data_off + payload_len as usize;

        let mut data = vec![0u8; stack_off + stack_size];
        data[0..2].copy_from_slice(&stack_count.to_be_bytes());
        for i in 0..usize::from(stack_count) {
            let r = 4 + i * TxstTag::STACK_REF_SIZE;
            data[r..r + 4].copy_from_slice(&(stack_off as u32).to_be_bytes());
            data[r + 4..r + 8].copy_from_slice(&(stack_size as u32).to_be_bytes());
        }
        data[stack_off..stack_off + 2].copy_from_slice(&tex_count.to_be_bytes());
        for j in 0..usize::from(tex_count) {
            let h = stack_off + 4 + j * TxstTexture::HEADER_SIZE;
            data[h..h + 4].copy_from_slice(&(tex_data_off as u32).to_be_bytes());
            data[h + 4..h + 8].copy_from_slice(&payload_len.to_be_bytes());
            data[h + 8..h + 10].copy_from_slice(&TxstFormat::Raw8.to_raw().to_be_bytes());
            data[h + 12..h + 14].copy_from_slice(&16u16.to_be_bytes());
            data[h + 14..h + 16].copy_from_slice(&16u16.to_be_bytes());
        }

        let err = TxstTag::from_bytes(&data).expect_err("aliased txst must be rejected");
        assert!(err.to_string().contains("exceed cap"), "{err}");
    }

    #[test]
    fn txst_rejects_oversized_dimensions_and_decodes_luma() {
        let oversized = TxstTexture {
            format: TxstFormat::Raw8,
            flags: 0,
            width: TxstTexture::MAX_DIMENSION + 1,
            height: 4,
            metadata: [0; 3],
            data: Vec::new(),
        };
        assert!(oversized.decode_rgba().is_err());
        assert!(oversized.decode_luma().is_err());

        let raw8 = TxstTexture {
            format: TxstFormat::Raw8,
            flags: 0,
            width: 2,
            height: 2,
            metadata: [0; 3],
            data: vec![10, 20, 30, 40],
        };
        assert_eq!(raw8.decode_luma().expect("raw8 luma"), vec![10, 20, 30, 40]);

        let rgb = TxstTexture {
            format: TxstFormat::RawRgb24,
            flags: 0,
            width: 2,
            height: 1,
            metadata: [0; 3],
            data: vec![11, 22, 33, 44, 55, 66],
        };
        assert_eq!(rgb.decode_luma().expect("rgb luma"), vec![11, 44]);
    }
}
