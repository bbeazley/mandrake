use crate::MovError;

#[derive(Debug, Clone, Copy)]
pub struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    #[inline]
    pub fn bit_pos(&self) -> usize {
        self.bit_pos
    }

    #[inline]
    pub fn total_bits(&self) -> usize {
        self.data.len().saturating_mul(8)
    }

    #[inline]
    pub fn remaining_bits(&self) -> usize {
        self.total_bits().saturating_sub(self.bit_pos)
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.remaining_bits() == 0
    }

    #[inline]
    pub fn is_byte_aligned(&self) -> bool {
        self.bit_pos.is_multiple_of(8)
    }

    #[inline]
    pub fn set_bit_pos(&mut self, pos: usize) -> Result<(), MovError> {
        if pos > self.total_bits() {
            return Err(MovError::Truncated("bitstream seek"));
        }
        self.bit_pos = pos;
        Ok(())
    }

    #[inline]
    pub fn byte_align(&mut self) {
        let rem = self.bit_pos & 7;
        if rem != 0 {
            self.bit_pos = self.bit_pos.saturating_add(8 - rem).min(self.total_bits());
        }
    }

    #[inline]
    pub fn remaining_bytes(&self) -> &'a [u8] {
        let byte_idx = (self.bit_pos >> 3).min(self.data.len());
        &self.data[byte_idx..]
    }

    #[inline]
    fn load_window(&self) -> u64 {
        let byte_idx = self.bit_pos >> 3;
        if let Some(bytes) = self.data.get(byte_idx..byte_idx + 8) {
            u64::from_be_bytes(bytes.try_into().unwrap())
        } else {
            let mut buf = [0u8; 8];
            let tail = self.data.get(byte_idx..).unwrap_or(&[]);
            buf[..tail.len()].copy_from_slice(tail);
            u64::from_be_bytes(buf)
        }
    }

    #[inline]
    pub fn peek_bits_padded(&self, n: u32) -> u32 {
        if n == 0 || n > 32 {
            return 0;
        }
        let bit_off = (self.bit_pos & 7) as u32;
        let word = self.load_window();
        ((word << bit_off) >> (64 - n)) as u32
    }

    #[inline]
    pub fn peek_bits(&self, n: u32) -> Result<u32, MovError> {
        if n > 32 {
            return Err(MovError::Corrupt("bit read width exceeds 32"));
        }
        if n == 0 {
            return Ok(0);
        }
        if self.remaining_bits() < n as usize {
            return Err(MovError::Truncated("bitstream"));
        }
        Ok(self.peek_bits_padded(n))
    }

    #[inline]
    pub fn read_bits(&mut self, n: u32) -> Result<u32, MovError> {
        let value = self.peek_bits(n)?;
        self.bit_pos += n as usize;
        Ok(value)
    }

    #[inline]
    pub fn read_signed_bits(&mut self, n: u32) -> Result<i32, MovError> {
        if n == 0 {
            return Ok(0);
        }
        let raw = self.read_bits(n)?;
        let shift = 32 - n;
        Ok(((raw << shift) as i32) >> shift)
    }

    #[inline]
    pub fn read_bit(&mut self) -> Result<bool, MovError> {
        Ok(self.read_bits(1)? != 0)
    }

    #[inline]
    pub fn skip_bits(&mut self, n: usize) -> Result<(), MovError> {
        if self.remaining_bits() < n {
            return Err(MovError::Truncated("bitstream"));
        }
        self.bit_pos += n;
        Ok(())
    }

    #[inline]
    pub fn read_u8(&mut self) -> Result<u8, MovError> {
        Ok(self.read_bits(8)? as u8)
    }

    #[inline]
    pub fn read_u16(&mut self) -> Result<u16, MovError> {
        Ok(self.read_bits(16)? as u16)
    }

    #[inline]
    pub fn read_u32(&mut self) -> Result<u32, MovError> {
        self.read_bits(32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_msb_first_across_boundaries() {
        let data = [
            0b1011_0100,
            0b1100_1010,
            0x5A,
            0xF0,
            0x12,
            0x34,
            0x56,
            0x78,
            0x9A,
        ];
        let mut r = BitReader::new(&data);

        assert_eq!(r.total_bits(), 72);
        assert_eq!(r.remaining_bits(), 72);
        assert!(!r.is_empty());
        assert!(r.is_byte_aligned());

        assert!(r.read_bit().unwrap());
        assert!(!r.read_bit().unwrap());
        assert_eq!(r.bit_pos(), 2);
        assert!(!r.is_byte_aligned());

        assert_eq!(r.peek_bits(6).unwrap(), 0b11_0100);
        assert_eq!(r.read_bits(6).unwrap(), 0b11_0100);
        assert!(r.is_byte_aligned());

        assert_eq!(r.read_bits(0).unwrap(), 0);
        assert_eq!(r.read_bits(12).unwrap(), 0xCA5);
        assert_eq!(r.read_bits(4).unwrap(), 0xA);
        assert_eq!(r.read_u8().unwrap(), 0xF0);
        assert_eq!(r.read_u16().unwrap(), 0x1234);
        assert_eq!(r.read_bits(24).unwrap(), 0x56789A);
        assert_eq!(r.remaining_bits(), 0);
        assert!(r.is_empty());
    }

    #[test]
    fn reads_full_32_bits_unaligned() {
        let data = [0x80, 0x12, 0x34, 0x56, 0x78];
        let mut r = BitReader::new(&data);
        assert!(r.read_bit().unwrap());
        assert_eq!(r.read_u32().unwrap(), 0x0024_68AC);
        assert_eq!(r.read_bits(7).unwrap(), 0x78);
        assert!(r.is_empty());
    }

    #[test]
    fn reads_tail_without_eight_byte_window() {
        let data = [0xDE, 0xAD, 0xBE];
        let mut r = BitReader::new(&data);
        assert_eq!(r.read_bits(4).unwrap(), 0xD);
        assert_eq!(r.read_bits(16).unwrap(), 0xEADB);
        assert_eq!(r.peek_bits_padded(8), 0xE0);
        assert_eq!(r.read_bits(4).unwrap(), 0xE);
        assert_eq!(r.peek_bits_padded(8), 0);
    }

    #[test]
    fn byte_align_skip_and_seek() {
        let data = [0xFF, 0x12, 0x34, 0x56];
        let mut r = BitReader::new(&data);
        r.byte_align();
        assert_eq!(r.bit_pos(), 0);

        r.skip_bits(3).unwrap();
        assert_eq!(r.bit_pos(), 3);
        r.byte_align();
        assert_eq!(r.bit_pos(), 8);
        assert_eq!(r.remaining_bytes(), &[0x12, 0x34, 0x56]);

        r.set_bit_pos(16).unwrap();
        assert_eq!(r.read_u16().unwrap(), 0x3456);
        assert!(r.set_bit_pos(33).is_err());
    }

    #[test]
    fn signed_bits() {
        let data = [0b1111_0111, 0b1000_0000];
        let mut r = BitReader::new(&data);
        assert_eq!(r.read_signed_bits(4).unwrap(), -1);
        assert_eq!(r.read_signed_bits(4).unwrap(), 7);
        assert_eq!(r.read_signed_bits(1).unwrap(), -1);
        assert_eq!(r.read_signed_bits(0).unwrap(), 0);
    }

    #[test]
    fn handles_truncation_and_invalid_widths_without_panic() {
        let mut empty = BitReader::new(&[]);
        assert!(empty.is_empty());
        assert_eq!(empty.remaining_bits(), 0);
        assert_eq!(empty.peek_bits(0).unwrap(), 0);
        assert_eq!(empty.peek_bits_padded(16), 0);
        assert_eq!(empty.read_bit(), Err(MovError::Truncated("bitstream")));
        assert_eq!(empty.read_bits(1), Err(MovError::Truncated("bitstream")));
        assert_eq!(empty.skip_bits(1), Err(MovError::Truncated("bitstream")));
        assert_eq!(
            empty.read_bits(33),
            Err(MovError::Corrupt("bit read width exceeds 32"))
        );
        assert_eq!(empty.peek_bits_padded(33), 0);
        empty.byte_align();
        assert_eq!(empty.bit_pos(), 0);
    }
}
