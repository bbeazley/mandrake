use crate::MovError;
use crate::bits::BitReader;

use super::tables::{DEFAULT_INTER_QUANT_MATRIX, DEFAULT_INTRA_QUANT_MATRIX, ZIGZAG_SCAN};

pub const VOP_START_CODE: u8 = 0xB6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VopCodingType {
    Intra,
    Predictive,
}

#[derive(Debug, Clone)]
pub struct VolHeader {
    pub width: u32,
    pub height: u32,
    pub time_increment_bits: u32,
    pub quant_type_mpeg: bool,
    pub intra_quant_matrix: [u8; 64],
    pub inter_quant_matrix: [u8; 64],
    pub resync_marker_disable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VopHeader {
    pub coding_type: VopCodingType,
    pub coded: bool,
    pub rounding_type: u8,
    pub intra_dc_vlc_thr: u8,
    pub quant: u8,
    pub fcode_forward: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoPacketHeader {
    pub macroblock_number: usize,
    pub quant: u8,
    pub intra_dc_vlc_thr: Option<u8>,
    pub fcode_forward: Option<u8>,
}

pub fn find_start_code(data: &[u8], from: usize) -> Option<(usize, u8)> {
    if data.len() < 4 || from + 4 > data.len() {
        return None;
    }
    let mut i = from;
    while i + 3 < data.len() {
        if data[i] == 0x00 && data[i + 1] == 0x00 && data[i + 2] == 0x01 {
            return Some((i, data[i + 3]));
        }
        i += 1;
    }
    None
}

pub fn parse_vol_from_bytes(data: &[u8]) -> Result<Option<VolHeader>, MovError> {
    let mut pos = 0usize;
    while let Some((sc_pos, code)) = find_start_code(data, pos) {
        if (0x20..=0x2F).contains(&code) {
            let mut reader = BitReader::new(&data[sc_pos + 4..]);
            return Ok(Some(parse_vol(&mut reader)?));
        }
        pos = sc_pos + 3;
    }
    Ok(None)
}

pub fn parse_vol(reader: &mut BitReader<'_>) -> Result<VolHeader, MovError> {
    let _random_accessible_vol = reader.read_bit()?;
    let _video_object_type_indication = reader.read_bits(8)?;
    let is_object_layer_identifier = reader.read_bit()?;
    let verid = if is_object_layer_identifier {
        let v = reader.read_bits(4)?;
        let _priority = reader.read_bits(3)?;
        v
    } else {
        1
    };

    let aspect_ratio_info = reader.read_bits(4)?;
    if aspect_ratio_info == 15 {
        let _par_width = reader.read_bits(8)?;
        let _par_height = reader.read_bits(8)?;
    }

    let vol_control_parameters = reader.read_bit()?;
    if vol_control_parameters {
        let chroma_format = reader.read_bits(2)?;
        if chroma_format != 1 {
            return Err(MovError::Unsupported("non-4:2:0 chroma format"));
        }
        let _low_delay = reader.read_bit()?;
        let vbv_parameters = reader.read_bit()?;
        if vbv_parameters {
            reader.skip_bits(79)?;
        }
    }

    let shape = reader.read_bits(2)?;
    if shape != 0 {
        return Err(MovError::Unsupported("non-rectangular VOL shape"));
    }

    let _marker = reader.read_bit()?;
    let time_increment_resolution = reader.read_bits(16)? as u16;
    if time_increment_resolution == 0 {
        return Err(MovError::Corrupt("zero vop_time_increment_resolution"));
    }
    let time_increment_bits = if time_increment_resolution <= 1 {
        1
    } else {
        u32::from(time_increment_resolution - 1).ilog2() + 1
    };

    let _marker = reader.read_bit()?;
    let fixed_vop_rate = reader.read_bit()?;
    if fixed_vop_rate {
        let _fixed_vop_time_increment = reader.read_bits(time_increment_bits)?;
    }

    let _marker = reader.read_bit()?;
    let width = reader.read_bits(13)?;
    let _marker = reader.read_bit()?;
    let height = reader.read_bits(13)?;
    let _marker = reader.read_bit()?;
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return Err(MovError::Corrupt("invalid VOL dimensions"));
    }

    let interlaced = reader.read_bit()?;
    if interlaced {
        return Err(MovError::Unsupported("interlaced MPEG-4 video"));
    }
    let obmc_disable = reader.read_bit()?;
    if !obmc_disable {
        return Err(MovError::Unsupported("OBMC enabled"));
    }

    let sprite_bits = if verid == 1 { 1 } else { 2 };
    let sprite_enable = reader.read_bits(sprite_bits)?;
    if sprite_enable != 0 {
        return Err(MovError::Unsupported("sprite/GMC MPEG-4 video"));
    }

    let not_8_bit = reader.read_bit()?;
    if not_8_bit {
        return Err(MovError::Unsupported("non-8-bit MPEG-4 video"));
    }

    let quant_type_mpeg = reader.read_bit()?;
    let mut intra_quant_matrix = DEFAULT_INTRA_QUANT_MATRIX;
    let mut inter_quant_matrix = DEFAULT_INTER_QUANT_MATRIX;
    if quant_type_mpeg {
        let load_intra = reader.read_bit()?;
        if load_intra {
            load_quant_matrix(reader, &mut intra_quant_matrix)?;
        }
        let load_inter = reader.read_bit()?;
        if load_inter {
            load_quant_matrix(reader, &mut inter_quant_matrix)?;
        }
    }

    if verid != 1 {
        let quarter_sample = reader.read_bit()?;
        if quarter_sample {
            return Err(MovError::Unsupported("quarter-pel motion compensation"));
        }
    }

    let complexity_estimation_disable = reader.read_bit()?;
    if !complexity_estimation_disable {
        return Err(MovError::Unsupported("complexity estimation header"));
    }

    let resync_marker_disable = reader.read_bit()?;
    let data_partitioned = reader.read_bit()?;
    if data_partitioned {
        return Err(MovError::Unsupported("data partitioned MPEG-4 video"));
    }

    if verid != 1 {
        let newpred_enable = reader.read_bit()?;
        if newpred_enable {
            return Err(MovError::Unsupported("NEWPRED MPEG-4 video"));
        }
        let reduced_resolution_vop_enable = reader.read_bit()?;
        if reduced_resolution_vop_enable {
            return Err(MovError::Unsupported("reduced resolution VOP"));
        }
    }

    let scalability = reader.read_bit()?;
    if scalability {
        return Err(MovError::Unsupported("scalable MPEG-4 video"));
    }

    Ok(VolHeader {
        width,
        height,
        time_increment_bits,
        quant_type_mpeg,
        intra_quant_matrix,
        inter_quant_matrix,
        resync_marker_disable,
    })
}

fn load_quant_matrix(reader: &mut BitReader<'_>, matrix: &mut [u8; 64]) -> Result<(), MovError> {
    let mut last = 0u8;
    let mut i = 0usize;
    while i < 64 {
        let val = reader.read_u8()?;
        if val == 0 {
            if i == 0 {
                return Err(MovError::Corrupt("zero first entry in custom quant matrix"));
            }
            while i < 64 {
                matrix[ZIGZAG_SCAN[i] as usize] = last;
                i += 1;
            }
            return Ok(());
        }
        last = val;
        matrix[ZIGZAG_SCAN[i] as usize] = val;
        i += 1;
    }
    Ok(())
}

pub fn parse_vop_header(
    reader: &mut BitReader<'_>,
    vol: &VolHeader,
) -> Result<VopHeader, MovError> {
    let coding_type = match reader.read_bits(2)? {
        0 => VopCodingType::Intra,
        1 => VopCodingType::Predictive,
        2 => return Err(MovError::Unsupported("B-VOP")),
        _ => return Err(MovError::Unsupported("S-VOP")),
    };

    let mut modulo_ones = 0u32;
    while reader.read_bit()? {
        modulo_ones += 1;
        if modulo_ones > 64 {
            return Err(MovError::Corrupt("runaway modulo_time_base"));
        }
    }

    let _marker1 = reader.read_bit()?;
    let _vop_time_increment = reader.read_bits(vol.time_increment_bits)?;
    let _marker2 = reader.read_bit()?;

    let coded = reader.read_bit()?;
    if !coded {
        return Ok(VopHeader {
            coding_type,
            coded: false,
            rounding_type: 0,
            intra_dc_vlc_thr: 0,
            quant: 1,
            fcode_forward: 1,
        });
    }

    let rounding_type = if coding_type == VopCodingType::Predictive {
        reader.read_bits(1)? as u8
    } else {
        0
    };

    let intra_dc_vlc_thr = reader.read_bits(3)? as u8;
    let quant = reader.read_bits(5)? as u8;
    if quant == 0 {
        return Err(MovError::Corrupt("zero vop_quant"));
    }

    let fcode_forward = if coding_type == VopCodingType::Predictive {
        let fc = reader.read_bits(3)? as u8;
        if fc == 0 {
            return Err(MovError::Corrupt("zero vop_fcode_forward"));
        }
        fc
    } else {
        1
    };

    Ok(VopHeader {
        coding_type,
        coded: true,
        rounding_type,
        intra_dc_vlc_thr,
        quant,
        fcode_forward,
    })
}

pub fn try_parse_video_packet_header(
    reader: &mut BitReader<'_>,
    vol: &VolHeader,
    vop: &VopHeader,
    mb_count: usize,
) -> Result<Option<VideoPacketHeader>, MovError> {
    let resync_len = match vop.coding_type {
        VopCodingType::Intra => 17u32,
        VopCodingType::Predictive => 16u32 + u32::from(vop.fcode_forward),
    };

    let saved = reader.bit_pos();
    let stuff_len = 8 - (saved & 7);
    let mut matched = false;

    if reader.remaining_bits() >= stuff_len + resync_len as usize {
        let stuff = reader.peek_bits(stuff_len as u32)?;
        let expected_stuff = (1u32 << (stuff_len - 1)) - 1;
        if stuff == expected_stuff {
            reader.skip_bits(stuff_len)?;
            if reader.peek_bits(resync_len)? == 1 {
                reader.skip_bits(resync_len as usize)?;
                matched = true;
            } else {
                reader.set_bit_pos(saved)?;
            }
        }
    }

    if !matched
        && reader.is_byte_aligned()
        && reader.remaining_bits() >= resync_len as usize
        && reader.peek_bits(resync_len)? == 1
    {
        reader.skip_bits(resync_len as usize)?;
        matched = true;
    }

    if !matched {
        return Ok(None);
    }

    let mb_num_bits = if mb_count <= 1 {
        1
    } else {
        (mb_count - 1).ilog2() + 1
    };
    let macroblock_number = reader.read_bits(mb_num_bits)? as usize;
    if macroblock_number >= mb_count {
        return Err(MovError::Corrupt(
            "video packet macroblock_number out of range",
        ));
    }
    let quant = reader.read_bits(5)? as u8;
    if quant == 0 {
        return Err(MovError::Corrupt("zero video packet quant_scale"));
    }

    let hec = reader.read_bit()?;
    let (intra_dc_vlc_thr, fcode_forward) = if hec {
        let mut modulo_ones = 0u32;
        while reader.read_bit()? {
            modulo_ones += 1;
            if modulo_ones > 64 {
                return Err(MovError::Corrupt("runaway HEC modulo_time_base"));
            }
        }
        let _m1 = reader.read_bit()?;
        let _tinc = reader.read_bits(vol.time_increment_bits)?;
        let _m2 = reader.read_bit()?;
        let _ct = reader.read_bits(2)?;
        let thr = reader.read_bits(3)? as u8;
        let fc = if vop.coding_type == VopCodingType::Predictive {
            let f = reader.read_bits(3)? as u8;
            if f == 0 {
                return Err(MovError::Corrupt("zero HEC fcode_forward"));
            }
            Some(f)
        } else {
            None
        };
        (Some(thr), fc)
    } else {
        (None, None)
    };

    Ok(Some(VideoPacketHeader {
        macroblock_number,
        quant,
        intra_dc_vlc_thr,
        fcode_forward,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_ltoe_vol_extradata() {
        let esds: [u8; 47] = [
            0x00, 0x00, 0x01, 0xb0, 0x01, 0x00, 0x00, 0x01, 0xb5, 0x89, 0x13, 0x00, 0x00, 0x01,
            0x00, 0x00, 0x00, 0x01, 0x20, 0x00, 0xc4, 0x8d, 0x88, 0x5d, 0xad, 0x20, 0x04, 0x60,
            0x14, 0x43, 0x00, 0x00, 0x01, 0xb2, 0x4c, 0x61, 0x76, 0x63, 0x36, 0x31, 0x2e, 0x31,
            0x39, 0x2e, 0x31, 0x30, 0x30,
        ];
        let vol = parse_vol_from_bytes(&esds).unwrap().unwrap();
        assert_eq!(vol.width, 1024);
        assert_eq!(vol.height, 768);
        assert_eq!(vol.time_increment_bits, 12);
        assert!(!vol.quant_type_mpeg);
        assert!(!vol.resync_marker_disable);
    }

    #[test]
    fn rejects_b_vop_cleanly() {
        let vol = VolHeader {
            width: 16,
            height: 16,
            time_increment_bits: 5,
            quant_type_mpeg: false,
            intra_quant_matrix: DEFAULT_INTRA_QUANT_MATRIX,
            inter_quant_matrix: DEFAULT_INTER_QUANT_MATRIX,
            resync_marker_disable: true,
        };
        let bytes = [0b1001_0000, 0b0110_0000];
        let mut r = BitReader::new(&bytes);
        assert!(matches!(
            parse_vop_header(&mut r, &vol),
            Err(MovError::Unsupported(_))
        ));
    }
}
