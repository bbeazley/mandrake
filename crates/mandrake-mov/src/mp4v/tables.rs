use crate::MovError;
use crate::bits::BitReader;

pub const ZIGZAG_SCAN: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

pub const ALT_HORIZONTAL_SCAN: [u8; 64] = [
    0, 1, 2, 3, 8, 9, 16, 17, 10, 11, 4, 5, 6, 7, 15, 14, 13, 12, 19, 18, 24, 25, 32, 33, 26, 27,
    20, 21, 22, 23, 28, 29, 30, 31, 34, 35, 40, 41, 48, 49, 42, 43, 36, 37, 38, 39, 44, 45, 46, 47,
    50, 51, 56, 57, 58, 59, 52, 53, 54, 55, 60, 61, 62, 63,
];

pub const ALT_VERTICAL_SCAN: [u8; 64] = [
    0, 8, 16, 24, 1, 9, 2, 10, 17, 25, 32, 40, 48, 56, 57, 49, 41, 33, 26, 18, 3, 11, 4, 12, 19,
    27, 34, 42, 50, 58, 35, 43, 51, 59, 20, 28, 5, 13, 6, 14, 21, 29, 36, 44, 52, 60, 37, 45, 53,
    61, 22, 30, 7, 15, 23, 31, 38, 46, 54, 62, 39, 47, 55, 63,
];

pub const DEFAULT_INTRA_QUANT_MATRIX: [u8; 64] = [
    8, 17, 18, 19, 21, 23, 25, 27, 17, 18, 19, 21, 23, 25, 27, 28, 20, 21, 22, 23, 24, 26, 28, 30,
    21, 22, 23, 24, 26, 28, 30, 32, 22, 23, 24, 26, 28, 30, 32, 35, 23, 24, 26, 28, 30, 32, 35, 38,
    25, 26, 28, 30, 32, 35, 38, 41, 27, 28, 30, 32, 35, 38, 41, 45,
];

pub const DEFAULT_INTER_QUANT_MATRIX: [u8; 64] = [
    16, 17, 18, 19, 20, 21, 22, 23, 17, 18, 19, 20, 21, 22, 23, 24, 18, 19, 20, 21, 22, 23, 24, 25,
    19, 20, 21, 22, 23, 24, 26, 27, 20, 21, 22, 23, 25, 26, 27, 28, 21, 22, 23, 24, 26, 27, 28, 30,
    22, 23, 24, 26, 27, 28, 30, 31, 23, 24, 25, 27, 28, 30, 31, 33,
];

pub const INTRA_DC_VLC_THR: [u8; 8] = [32, 13, 15, 17, 19, 21, 23, 0];

pub const DQUANT_TABLE: [i8; 4] = [-1, -2, 1, 2];

pub const CHROMA_4MV_ROUNDTAB: [i32; 16] = [0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MbType {
    Inter = 0,
    InterQ = 1,
    Inter4v = 2,
    Intra = 3,
    IntraQ = 4,
    Stuffing = 5,
}

impl MbType {
    #[inline]
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => MbType::Inter,
            1 => MbType::InterQ,
            2 => MbType::Inter4v,
            3 => MbType::Intra,
            4 => MbType::IntraQ,
            _ => MbType::Stuffing,
        }
    }

    #[inline]
    pub fn is_intra(self) -> bool {
        matches!(self, MbType::Intra | MbType::IntraQ)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mcbpc {
    pub mb_type: MbType,
    pub cbpc: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tcoef {
    pub last: bool,
    pub run: u8,
    pub level: i16,
}

const MCBPC_INTRA_CODES: &[(u16, u8, u8, u8)] = &[
    (0b1, 1, 3, 0),
    (0b001, 3, 3, 1),
    (0b010, 3, 3, 2),
    (0b011, 3, 3, 3),
    (0b0001, 4, 4, 0),
    (0b000001, 6, 4, 1),
    (0b000010, 6, 4, 2),
    (0b000011, 6, 4, 3),
    (0b000000001, 9, 5, 0),
];

const MCBPC_INTER_CODES: &[(u16, u8, u8, u8)] = &[
    (0b1, 1, 0, 0),
    (0b0011, 4, 0, 1),
    (0b0010, 4, 0, 2),
    (0b000101, 6, 0, 3),
    (0b011, 3, 1, 0),
    (0b0000111, 7, 1, 1),
    (0b0000110, 7, 1, 2),
    (0b000000101, 9, 1, 3),
    (0b010, 3, 2, 0),
    (0b0000101, 7, 2, 1),
    (0b0000100, 7, 2, 2),
    (0b00000101, 8, 2, 3),
    (0b00011, 5, 3, 0),
    (0b00000100, 8, 3, 1),
    (0b00000011, 8, 3, 2),
    (0b0000011, 7, 3, 3),
    (0b000100, 6, 4, 0),
    (0b000000100, 9, 4, 1),
    (0b000000011, 9, 4, 2),
    (0b000000010, 9, 4, 3),
    (0b000000001, 9, 5, 0),
];

const CBPY_CODES: &[(u16, u8, u8)] = &[
    (0b0011, 4, 0),
    (0b00101, 5, 1),
    (0b00100, 5, 2),
    (0b1001, 4, 3),
    (0b00011, 5, 4),
    (0b0111, 4, 5),
    (0b000010, 6, 6),
    (0b1011, 4, 7),
    (0b00010, 5, 8),
    (0b000011, 6, 9),
    (0b0101, 4, 10),
    (0b1010, 4, 11),
    (0b0100, 4, 12),
    (0b1000, 4, 13),
    (0b0110, 4, 14),
    (0b11, 2, 15),
];

const MVD_PREFIX_CODES: &[(u16, u8, u8)] = &[
    (0b1, 1, 0),
    (0b01, 2, 1),
    (0b001, 3, 2),
    (0b0001, 4, 3),
    (0b000011, 6, 4),
    (0b0000101, 7, 5),
    (0b0000100, 7, 6),
    (0b0000011, 7, 7),
    (0b000001011, 9, 8),
    (0b000001010, 9, 9),
    (0b000001001, 9, 10),
    (0b0000010001, 10, 11),
    (0b0000010000, 10, 12),
    (0b0000001111, 10, 13),
    (0b0000001110, 10, 14),
    (0b0000001101, 10, 15),
    (0b0000001100, 10, 16),
    (0b0000001011, 10, 17),
    (0b0000001010, 10, 18),
    (0b0000001001, 10, 19),
    (0b0000001000, 10, 20),
    (0b0000000111, 10, 21),
    (0b0000000110, 10, 22),
    (0b0000000101, 10, 23),
    (0b0000000100, 10, 24),
    (0b00000000111, 11, 25),
    (0b00000000110, 11, 26),
    (0b00000000101, 11, 27),
    (0b00000000100, 11, 28),
    (0b00000000011, 11, 29),
    (0b00000000010, 11, 30),
    (0b000000000011, 12, 31),
    (0b000000000010, 12, 32),
];

const TCOEF_ESCAPE_CODE: u16 = 0b0000011;
const TCOEF_ESCAPE_LEN: u8 = 7;

const INTRA_TCOEF_CODES: &[(u16, u8, u8, u8, u8)] = &[
    (0b10, 2, 0, 0, 1),
    (0b110, 3, 0, 0, 2),
    (0b0111, 4, 1, 0, 1),
    (0b1110, 4, 0, 1, 1),
    (0b1111, 4, 0, 0, 3),
    (0b01011, 5, 0, 2, 1),
    (0b01100, 5, 0, 0, 5),
    (0b01101, 5, 0, 0, 4),
    (0b001100, 6, 1, 0, 2),
    (0b001101, 6, 0, 5, 1),
    (0b001110, 6, 1, 2, 1),
    (0b001111, 6, 1, 1, 1),
    (0b010000, 6, 0, 4, 1),
    (0b010001, 6, 0, 3, 1),
    (0b010010, 6, 0, 0, 8),
    (0b010011, 6, 0, 0, 7),
    (0b010100, 6, 0, 1, 2),
    (0b010101, 6, 0, 0, 6),
    (0b0010000, 7, 1, 4, 1),
    (0b0010001, 7, 1, 3, 1),
    (0b0010010, 7, 0, 6, 1),
    (0b0010011, 7, 1, 5, 1),
    (0b0010100, 7, 0, 7, 1),
    (0b0010101, 7, 0, 2, 2),
    (0b0010110, 7, 0, 1, 3),
    (0b0010111, 7, 0, 0, 9),
    (0b00010011, 8, 1, 8, 1),
    (0b00010100, 8, 1, 7, 1),
    (0b00010101, 8, 1, 6, 1),
    (0b00010110, 8, 1, 0, 3),
    (0b00010111, 8, 0, 10, 1),
    (0b00011000, 8, 0, 9, 1),
    (0b00011001, 8, 0, 8, 1),
    (0b00011010, 8, 1, 9, 1),
    (0b00011011, 8, 0, 3, 2),
    (0b00011100, 8, 0, 1, 4),
    (0b00011101, 8, 0, 0, 12),
    (0b00011110, 8, 0, 0, 11),
    (0b00011111, 8, 0, 0, 10),
    (0b000010001, 9, 1, 14, 1),
    (0b000010010, 9, 1, 13, 1),
    (0b000010011, 9, 1, 12, 1),
    (0b000010100, 9, 1, 11, 1),
    (0b000010101, 9, 1, 10, 1),
    (0b000010110, 9, 1, 1, 2),
    (0b000010111, 9, 1, 0, 4),
    (0b000011000, 9, 0, 12, 1),
    (0b000011001, 9, 0, 11, 1),
    (0b000011010, 9, 0, 7, 2),
    (0b000011011, 9, 0, 6, 2),
    (0b000011100, 9, 0, 5, 2),
    (0b000011101, 9, 0, 3, 3),
    (0b000011110, 9, 0, 2, 3),
    (0b000011111, 9, 0, 1, 6),
    (0b000100000, 9, 0, 1, 5),
    (0b000100001, 9, 0, 0, 16),
    (0b000100010, 9, 0, 4, 2),
    (0b000100011, 9, 0, 0, 15),
    (0b000100100, 9, 0, 0, 14),
    (0b000100101, 9, 0, 0, 13),
    (0b0000000100, 10, 1, 2, 2),
    (0b0000000101, 10, 1, 1, 3),
    (0b0000000110, 10, 1, 0, 5),
    (0b0000000111, 10, 0, 13, 1),
    (0b0000001000, 10, 0, 5, 3),
    (0b0000001001, 10, 0, 8, 2),
    (0b0000001010, 10, 0, 4, 3),
    (0b0000001011, 10, 0, 3, 4),
    (0b0000001100, 10, 0, 2, 4),
    (0b0000001101, 10, 0, 1, 7),
    (0b0000001110, 10, 0, 0, 20),
    (0b0000001111, 10, 0, 0, 19),
    (0b0000100000, 10, 0, 0, 18),
    (0b0000100001, 10, 0, 0, 17),
    (0b00000000100, 11, 1, 0, 7),
    (0b00000000101, 11, 1, 0, 6),
    (0b00000000110, 11, 0, 0, 22),
    (0b00000000111, 11, 0, 0, 21),
    (0b00000100000, 11, 0, 0, 23),
    (0b00000100001, 11, 0, 0, 24),
    (0b00000100010, 11, 0, 1, 8),
    (0b00000100011, 11, 0, 9, 2),
    (0b00000100100, 11, 1, 3, 2),
    (0b00000100101, 11, 1, 4, 2),
    (0b00000100110, 11, 1, 15, 1),
    (0b00000100111, 11, 1, 16, 1),
    (0b000001010000, 12, 0, 0, 25),
    (0b000001010001, 12, 0, 0, 26),
    (0b000001010010, 12, 0, 0, 27),
    (0b000001010011, 12, 0, 1, 9),
    (0b000001010100, 12, 0, 6, 3),
    (0b000001010101, 12, 0, 1, 10),
    (0b000001010110, 12, 0, 2, 5),
    (0b000001010111, 12, 0, 7, 3),
    (0b000001011000, 12, 0, 14, 1),
    (0b000001011001, 12, 1, 0, 8),
    (0b000001011010, 12, 1, 5, 2),
    (0b000001011011, 12, 1, 6, 2),
    (0b000001011100, 12, 1, 17, 1),
    (0b000001011101, 12, 1, 18, 1),
    (0b000001011110, 12, 1, 19, 1),
    (0b000001011111, 12, 1, 20, 1),
];

const INTER_TCOEF_CODES: &[(u16, u8, u8, u8, u8)] = &[
    (0b10, 2, 0, 0, 1),
    (0b110, 3, 0, 1, 1),
    (0b0111, 4, 1, 0, 1),
    (0b1110, 4, 0, 2, 1),
    (0b1111, 4, 0, 0, 2),
    (0b01011, 5, 0, 5, 1),
    (0b01100, 5, 0, 4, 1),
    (0b01101, 5, 0, 3, 1),
    (0b001100, 6, 1, 4, 1),
    (0b001101, 6, 1, 3, 1),
    (0b001110, 6, 1, 2, 1),
    (0b001111, 6, 1, 1, 1),
    (0b010000, 6, 0, 9, 1),
    (0b010001, 6, 0, 8, 1),
    (0b010010, 6, 0, 7, 1),
    (0b010011, 6, 0, 6, 1),
    (0b010100, 6, 0, 1, 2),
    (0b010101, 6, 0, 0, 3),
    (0b0010000, 7, 1, 8, 1),
    (0b0010001, 7, 1, 7, 1),
    (0b0010010, 7, 1, 6, 1),
    (0b0010011, 7, 1, 5, 1),
    (0b0010100, 7, 0, 12, 1),
    (0b0010101, 7, 0, 11, 1),
    (0b0010110, 7, 0, 10, 1),
    (0b0010111, 7, 0, 0, 4),
    (0b00010011, 8, 1, 16, 1),
    (0b00010100, 8, 1, 15, 1),
    (0b00010101, 8, 1, 14, 1),
    (0b00010110, 8, 1, 13, 1),
    (0b00010111, 8, 1, 12, 1),
    (0b00011000, 8, 1, 11, 1),
    (0b00011001, 8, 1, 10, 1),
    (0b00011010, 8, 1, 9, 1),
    (0b00011011, 8, 0, 14, 1),
    (0b00011100, 8, 0, 13, 1),
    (0b00011101, 8, 0, 2, 2),
    (0b00011110, 8, 0, 1, 3),
    (0b00011111, 8, 0, 0, 5),
    (0b000010001, 9, 1, 24, 1),
    (0b000010010, 9, 1, 23, 1),
    (0b000010011, 9, 1, 22, 1),
    (0b000010100, 9, 1, 21, 1),
    (0b000010101, 9, 1, 20, 1),
    (0b000010110, 9, 1, 19, 1),
    (0b000010111, 9, 1, 18, 1),
    (0b000011000, 9, 1, 17, 1),
    (0b000011001, 9, 1, 0, 2),
    (0b000011010, 9, 0, 22, 1),
    (0b000011011, 9, 0, 21, 1),
    (0b000011100, 9, 0, 20, 1),
    (0b000011101, 9, 0, 19, 1),
    (0b000011110, 9, 0, 18, 1),
    (0b000011111, 9, 0, 17, 1),
    (0b000100000, 9, 0, 16, 1),
    (0b000100001, 9, 0, 15, 1),
    (0b000100010, 9, 0, 4, 2),
    (0b000100011, 9, 0, 3, 2),
    (0b000100100, 9, 0, 0, 7),
    (0b000100101, 9, 0, 0, 6),
    (0b0000000100, 10, 1, 28, 1),
    (0b0000000101, 10, 1, 27, 1),
    (0b0000000110, 10, 1, 26, 1),
    (0b0000000111, 10, 1, 25, 1),
    (0b0000001000, 10, 0, 9, 2),
    (0b0000001001, 10, 0, 8, 2),
    (0b0000001010, 10, 0, 7, 2),
    (0b0000001011, 10, 0, 6, 2),
    (0b0000001100, 10, 0, 5, 2),
    (0b0000001101, 10, 0, 3, 3),
    (0b0000001110, 10, 0, 2, 3),
    (0b0000001111, 10, 0, 1, 4),
    (0b0000100000, 10, 0, 0, 9),
    (0b0000100001, 10, 0, 0, 8),
    (0b00000000100, 11, 1, 1, 2),
    (0b00000000101, 11, 1, 0, 3),
    (0b00000000110, 11, 0, 0, 11),
    (0b00000000111, 11, 0, 0, 10),
    (0b00000100000, 11, 0, 0, 12),
    (0b00000100001, 11, 0, 1, 5),
    (0b00000100010, 11, 0, 23, 1),
    (0b00000100011, 11, 0, 24, 1),
    (0b00000100100, 11, 1, 29, 1),
    (0b00000100101, 11, 1, 30, 1),
    (0b00000100110, 11, 1, 31, 1),
    (0b00000100111, 11, 1, 32, 1),
    (0b000001010000, 12, 0, 1, 6),
    (0b000001010001, 12, 0, 2, 4),
    (0b000001010010, 12, 0, 4, 3),
    (0b000001010011, 12, 0, 5, 3),
    (0b000001010100, 12, 0, 6, 3),
    (0b000001010101, 12, 0, 10, 2),
    (0b000001010110, 12, 0, 25, 1),
    (0b000001010111, 12, 0, 26, 1),
    (0b000001011000, 12, 1, 33, 1),
    (0b000001011001, 12, 1, 34, 1),
    (0b000001011010, 12, 1, 35, 1),
    (0b000001011011, 12, 1, 36, 1),
    (0b000001011100, 12, 1, 37, 1),
    (0b000001011101, 12, 1, 38, 1),
    (0b000001011110, 12, 1, 39, 1),
    (0b000001011111, 12, 1, 40, 1),
];

const fn build_mcbpc_lut(codes: &[(u16, u8, u8, u8)]) -> [u16; 512] {
    let mut lut = [0u16; 512];
    let mut i = 0;
    while i < codes.len() {
        let (code, len, mb_type, cbpc) = codes[i];
        let shift = 9 - len;
        let base = (code as usize) << shift;
        let count = 1usize << shift;
        let entry = ((mb_type as u16) << 8) | ((cbpc as u16) << 4) | (len as u16);
        let mut j = 0;
        while j < count {
            lut[base + j] = entry;
            j += 1;
        }
        i += 1;
    }
    lut
}

const fn build_cbpy_lut() -> [u8; 64] {
    let mut lut = [0u8; 64];
    let mut i = 0;
    while i < CBPY_CODES.len() {
        let (code, len, val) = CBPY_CODES[i];
        let shift = 6 - len;
        let base = (code as usize) << shift;
        let count = 1usize << shift;
        let entry = (val << 4) | len;
        let mut j = 0;
        while j < count {
            lut[base + j] = entry;
            j += 1;
        }
        i += 1;
    }
    lut
}

const fn build_mvd_lut() -> [u16; 4096] {
    let mut lut = [0u16; 4096];
    let mut i = 0;
    while i < MVD_PREFIX_CODES.len() {
        let (code, len, mag) = MVD_PREFIX_CODES[i];
        let shift = 12 - len;
        let base = (code as usize) << shift;
        let count = 1usize << shift;
        let entry = ((mag as u16) << 4) | (len as u16);
        let mut j = 0;
        while j < count {
            lut[base + j] = entry;
            j += 1;
        }
        i += 1;
    }
    lut
}

const fn build_tcoef_lut(codes: &[(u16, u8, u8, u8, u8)]) -> [u16; 4096] {
    let mut lut = [0u16; 4096];
    let esc_shift = 12 - TCOEF_ESCAPE_LEN;
    let esc_base = (TCOEF_ESCAPE_CODE as usize) << esc_shift;
    let esc_count = 1usize << esc_shift;
    let mut j = 0;
    while j < esc_count {
        lut[esc_base + j] = TCOEF_ESCAPE_LEN as u16;
        j += 1;
    }
    let mut i = 0;
    while i < codes.len() {
        let (code, len, last, run, level) = codes[i];
        let shift = 12 - len;
        let base = (code as usize) << shift;
        let count = 1usize << shift;
        let entry =
            ((last as u16) << 15) | ((run as u16) << 9) | ((level as u16) << 4) | (len as u16);
        let mut k = 0;
        while k < count {
            lut[base + k] = entry;
            k += 1;
        }
        i += 1;
    }
    lut
}

const fn build_lmax(codes: &[(u16, u8, u8, u8, u8)]) -> [[u8; 64]; 2] {
    let mut table = [[0u8; 64]; 2];
    let mut i = 0;
    while i < codes.len() {
        let (_, _, last, run, level) = codes[i];
        if level > table[last as usize][run as usize] {
            table[last as usize][run as usize] = level;
        }
        i += 1;
    }
    table
}

const fn build_rmax(codes: &[(u16, u8, u8, u8, u8)]) -> [[u8; 32]; 2] {
    let mut table = [[0u8; 32]; 2];
    let mut i = 0;
    while i < codes.len() {
        let (_, _, last, run, level) = codes[i];
        if run > table[last as usize][level as usize] {
            table[last as usize][level as usize] = run;
        }
        i += 1;
    }
    table
}

const MCBPC_INTRA_LUT: [u16; 512] = build_mcbpc_lut(MCBPC_INTRA_CODES);
const MCBPC_INTER_LUT: [u16; 512] = build_mcbpc_lut(MCBPC_INTER_CODES);
const CBPY_LUT: [u8; 64] = build_cbpy_lut();
const MVD_LUT: [u16; 4096] = build_mvd_lut();
const INTRA_TCOEF_LUT: [u16; 4096] = build_tcoef_lut(INTRA_TCOEF_CODES);
const INTER_TCOEF_LUT: [u16; 4096] = build_tcoef_lut(INTER_TCOEF_CODES);
const INTRA_LMAX: [[u8; 64]; 2] = build_lmax(INTRA_TCOEF_CODES);
const INTER_LMAX: [[u8; 64]; 2] = build_lmax(INTER_TCOEF_CODES);
const INTRA_RMAX: [[u8; 32]; 2] = build_rmax(INTRA_TCOEF_CODES);
const INTER_RMAX: [[u8; 32]; 2] = build_rmax(INTER_TCOEF_CODES);

#[inline]
pub fn decode_mcbpc_intra(reader: &mut BitReader<'_>) -> Result<Mcbpc, MovError> {
    decode_mcbpc(reader, &MCBPC_INTRA_LUT)
}

#[inline]
pub fn decode_mcbpc_inter(reader: &mut BitReader<'_>) -> Result<Mcbpc, MovError> {
    decode_mcbpc(reader, &MCBPC_INTER_LUT)
}

#[inline]
fn decode_mcbpc(reader: &mut BitReader<'_>, lut: &[u16; 512]) -> Result<Mcbpc, MovError> {
    let peek = reader.peek_bits_padded(9) as usize;
    let entry = lut[peek];
    let len = (entry & 0xF) as usize;
    if len == 0 {
        return Err(MovError::Corrupt("invalid MCBPC VLC"));
    }
    reader.skip_bits(len)?;
    Ok(Mcbpc {
        mb_type: MbType::from_u8((entry >> 8) as u8),
        cbpc: ((entry >> 4) & 0x3) as u8,
    })
}

#[inline]
pub fn decode_cbpy(reader: &mut BitReader<'_>, is_intra: bool) -> Result<u8, MovError> {
    let peek = reader.peek_bits_padded(6) as usize;
    let entry = CBPY_LUT[peek];
    let len = (entry & 0xF) as usize;
    if len == 0 {
        return Err(MovError::Corrupt("invalid CBPY VLC"));
    }
    reader.skip_bits(len)?;
    let val = entry >> 4;
    Ok(if is_intra { val } else { (!val) & 0xF })
}

#[inline]
pub fn decode_mvd(reader: &mut BitReader<'_>) -> Result<i32, MovError> {
    let peek = reader.peek_bits_padded(12) as usize;
    let entry = MVD_LUT[peek];
    let len = (entry & 0xF) as usize;
    if len == 0 {
        return Err(MovError::Corrupt("invalid MVD VLC"));
    }
    reader.skip_bits(len)?;
    let mag = (entry >> 4) as i32;
    if mag == 0 {
        return Ok(0);
    }
    let negative = reader.read_bit()?;
    Ok(if negative { -mag } else { mag })
}

#[inline]
pub fn decode_dc_size_luma(reader: &mut BitReader<'_>) -> Result<u32, MovError> {
    let peek = reader.peek_bits_padded(11);
    let (size, len) = match peek >> 8 {
        0b110 | 0b111 => (1, 2),
        0b100 | 0b101 => (2, 2),
        0b011 => (0, 3),
        0b010 => (3, 3),
        0b001 => (4, 3),
        _ => {
            if peek == 0 {
                return Err(MovError::Corrupt("invalid luma DC size VLC"));
            }
            let lz = (peek << 21).leading_zeros();
            (lz + 2, (lz + 1) as usize)
        }
    };
    reader.skip_bits(len)?;
    Ok(size)
}

#[inline]
pub fn decode_dc_size_chroma(reader: &mut BitReader<'_>) -> Result<u32, MovError> {
    let peek = reader.peek_bits_padded(12);
    let (size, len) = match peek >> 10 {
        0b11 => (0, 2),
        0b10 => (1, 2),
        0b01 => (2, 2),
        _ => {
            if peek == 0 {
                return Err(MovError::Corrupt("invalid chroma DC size VLC"));
            }
            let lz = (peek << 20).leading_zeros();
            (lz + 1, (lz + 1) as usize)
        }
    };
    reader.skip_bits(len)?;
    Ok(size)
}

#[inline]
pub fn decode_dc_diff(reader: &mut BitReader<'_>, size: u32) -> Result<i32, MovError> {
    if size == 0 {
        return Ok(0);
    }
    let raw = reader.read_bits(size)? as i32;
    let half = 1i32 << (size - 1);
    let diff = if raw < half {
        raw - ((1i32 << size) - 1)
    } else {
        raw
    };
    if size > 8 {
        let _marker = reader.read_bit()?;
    }
    Ok(diff)
}

#[inline]
pub fn decode_tcoef(reader: &mut BitReader<'_>, is_intra: bool) -> Result<Tcoef, MovError> {
    let lut = if is_intra {
        &INTRA_TCOEF_LUT
    } else {
        &INTER_TCOEF_LUT
    };
    let peek = reader.peek_bits_padded(12) as usize;
    let entry = lut[peek];
    let len = (entry & 0xF) as usize;
    if len == 0 {
        return Err(MovError::Corrupt("invalid TCOEF VLC"));
    }
    reader.skip_bits(len)?;
    let level_mag = ((entry >> 4) & 0x1F) as i16;
    if level_mag != 0 {
        let negative = reader.read_bit()?;
        let last = (entry >> 15) != 0;
        let run = ((entry >> 9) & 0x3F) as u8;
        return Ok(Tcoef {
            last,
            run,
            level: if negative { -level_mag } else { level_mag },
        });
    }

    let esc1 = reader.read_bit()?;
    if !esc1 {
        let p2 = reader.peek_bits_padded(12) as usize;
        let e2 = lut[p2];
        let l2 = (e2 & 0xF) as usize;
        let mag2 = ((e2 >> 4) & 0x1F) as i16;
        if l2 == 0 || mag2 == 0 {
            return Err(MovError::Corrupt("invalid TCOEF escape-1 VLC"));
        }
        reader.skip_bits(l2)?;
        let negative = reader.read_bit()?;
        let last = (e2 >> 15) != 0;
        let run = ((e2 >> 9) & 0x3F) as u8;
        let lmax_tbl = if is_intra { &INTRA_LMAX } else { &INTER_LMAX };
        let lmax = i16::from(lmax_tbl[usize::from(last)][run as usize]);
        if lmax == 0 {
            return Err(MovError::Corrupt("invalid TCOEF escape-1 LMAX"));
        }
        let mag = mag2 + lmax;
        return Ok(Tcoef {
            last,
            run,
            level: if negative { -mag } else { mag },
        });
    }

    let esc2 = reader.read_bit()?;
    if !esc2 {
        let p2 = reader.peek_bits_padded(12) as usize;
        let e2 = lut[p2];
        let l2 = (e2 & 0xF) as usize;
        let mag2 = ((e2 >> 4) & 0x1F) as i16;
        if l2 == 0 || mag2 == 0 {
            return Err(MovError::Corrupt("invalid TCOEF escape-2 VLC"));
        }
        reader.skip_bits(l2)?;
        let negative = reader.read_bit()?;
        let last = (e2 >> 15) != 0;
        let run2 = ((e2 >> 9) & 0x3F) as u8;
        let rmax_tbl = if is_intra { &INTRA_RMAX } else { &INTER_RMAX };
        let rmax = rmax_tbl[usize::from(last)][mag2 as usize];
        let run = run2.saturating_add(rmax).saturating_add(1);
        return Ok(Tcoef {
            last,
            run,
            level: if negative { -mag2 } else { mag2 },
        });
    }

    let last = reader.read_bit()?;
    let run = reader.read_bits(6)? as u8;
    let _marker1 = reader.read_bit()?;
    let level = reader.read_signed_bits(12)? as i16;
    let _marker2 = reader.read_bit()?;
    Ok(Tcoef { last, run, level })
}

#[inline]
pub fn dc_scaler(quant: u8, is_luma: bool) -> i32 {
    let q = i32::from(quant);
    if is_luma {
        if q <= 4 {
            8
        } else if q <= 8 {
            2 * q
        } else if q <= 24 {
            q + 8
        } else {
            2 * q - 16
        }
    } else if q <= 4 {
        8
    } else if q <= 24 {
        (q + 13) / 2
    } else {
        q - 6
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_prefix_free(codes: &[(u16, u8)], max_len: u8) {
        let size = 1usize << max_len;
        let mut used = vec![false; size];
        for &(code, len) in codes {
            assert!(len >= 1 && len <= max_len);
            let shift = max_len - len;
            let base = (code as usize) << shift;
            let count = 1usize << shift;
            for slot in &mut used[base..base + count] {
                assert!(!*slot, "VLC prefix collision for code {code:#b} len {len}");
                *slot = true;
            }
        }
    }

    #[test]
    fn vlc_tables_are_prefix_free() {
        let mcbpc_i: Vec<_> = MCBPC_INTRA_CODES.iter().map(|c| (c.0, c.1)).collect();
        assert_prefix_free(&mcbpc_i, 9);

        let mcbpc_p: Vec<_> = MCBPC_INTER_CODES.iter().map(|c| (c.0, c.1)).collect();
        assert_prefix_free(&mcbpc_p, 9);

        let cbpy: Vec<_> = CBPY_CODES.iter().map(|c| (c.0, c.1)).collect();
        assert_prefix_free(&cbpy, 6);

        let mvd: Vec<_> = MVD_PREFIX_CODES.iter().map(|c| (c.0, c.1)).collect();
        assert_prefix_free(&mvd, 12);

        let mut intra_tc: Vec<_> = INTRA_TCOEF_CODES.iter().map(|c| (c.0, c.1)).collect();
        intra_tc.push((TCOEF_ESCAPE_CODE, TCOEF_ESCAPE_LEN));
        assert_prefix_free(&intra_tc, 12);

        let mut inter_tc: Vec<_> = INTER_TCOEF_CODES.iter().map(|c| (c.0, c.1)).collect();
        inter_tc.push((TCOEF_ESCAPE_CODE, TCOEF_ESCAPE_LEN));
        assert_prefix_free(&inter_tc, 12);
    }

    #[test]
    fn scan_tables_are_permutations() {
        for table in [&ZIGZAG_SCAN, &ALT_HORIZONTAL_SCAN, &ALT_VERTICAL_SCAN] {
            let mut seen = [false; 64];
            for &idx in table {
                assert!(idx < 64);
                assert!(!seen[idx as usize]);
                seen[idx as usize] = true;
            }
        }
    }

    #[test]
    fn lmax_and_rmax_match_spec_boundaries() {
        assert_eq!(INTRA_LMAX[0][0], 27);
        assert_eq!(INTRA_LMAX[0][1], 10);
        assert_eq!(INTRA_LMAX[1][0], 8);
        assert_eq!(INTRA_RMAX[0][1], 14);
        assert_eq!(INTRA_RMAX[1][1], 20);
        assert_eq!(INTER_LMAX[0][0], 12);
        assert_eq!(INTER_LMAX[1][0], 3);
        assert_eq!(INTER_RMAX[0][1], 26);
        assert_eq!(INTER_RMAX[1][1], 40);
    }

    #[test]
    fn dc_size_vlc_decodes_all_valid_sizes() {
        let luma_cases: &[(u32, u8, u32)] = &[
            (0b011, 3, 0),
            (0b11, 2, 1),
            (0b10, 2, 2),
            (0b010, 3, 3),
            (0b001, 3, 4),
            (0b0001, 4, 5),
            (0b00001, 5, 6),
            (0b000001, 6, 7),
            (0b0000001, 7, 8),
            (0b00000001, 8, 9),
            (0b000000001, 9, 10),
            (0b0000000001, 10, 11),
            (0b00000000001, 11, 12),
        ];
        for &(bits, len, expected) in luma_cases {
            let packed = (bits << (16 - len)) as u16;
            let bytes = packed.to_be_bytes();
            let mut r = BitReader::new(&bytes);
            assert_eq!(decode_dc_size_luma(&mut r).unwrap(), expected);
            assert_eq!(r.bit_pos(), len as usize);
        }

        let chroma_cases: &[(u32, u8, u32)] = &[
            (0b11, 2, 0),
            (0b10, 2, 1),
            (0b01, 2, 2),
            (0b001, 3, 3),
            (0b0001, 4, 4),
            (0b00001, 5, 5),
            (0b000001, 6, 6),
            (0b0000001, 7, 7),
            (0b00000001, 8, 8),
            (0b000000001, 9, 9),
            (0b0000000001, 10, 10),
            (0b00000000001, 11, 11),
            (0b000000000001, 12, 12),
        ];
        for &(bits, len, expected) in chroma_cases {
            let packed = (bits << (16 - len)) as u16;
            let bytes = packed.to_be_bytes();
            let mut r = BitReader::new(&bytes);
            assert_eq!(decode_dc_size_chroma(&mut r).unwrap(), expected);
            assert_eq!(r.bit_pos(), len as usize);
        }
    }
}
