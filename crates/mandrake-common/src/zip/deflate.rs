use std::io::{Read, Write};

use super::{VerifiedSink, ZipError};

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

pub(super) struct Crc32(u32);

impl Crc32 {
    pub(super) const fn new() -> Self {
        Self(0xffff_ffff)
    }

    pub(super) fn update(&mut self, data: &[u8]) {
        for &byte in data {
            let idx = ((self.0 ^ u32::from(byte)) & 0xff) as usize;
            self.0 = (self.0 >> 8) ^ CRC32_TABLE[idx];
        }
    }

    pub(super) const fn finalize(self) -> u32 {
        !self.0
    }
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = Crc32::new();
    c.update(data);
    c.finalize()
}

const DEFLATE_WINDOW_SIZE: usize = 32_768;
const MAX_HUFFMAN_BITS: usize = 15;
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];
const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

struct BitReader<R: Read> {
    reader: R,
    buf: [u8; 4096],
    pos: usize,
    len: usize,
    bits: u64,
    bit_count: u8,
}

impl<R: Read> BitReader<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            buf: [0u8; 4096],
            pos: 0,
            len: 0,
            bits: 0,
            bit_count: 0,
        }
    }

    fn read_byte(&mut self) -> Result<Option<u8>, ZipError> {
        if self.pos >= self.len {
            self.len = self.reader.read(&mut self.buf)?;
            self.pos = 0;
            if self.len == 0 {
                return Ok(None);
            }
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(Some(b))
    }

    fn ensure_bits(&mut self, n: u8) -> Result<(), ZipError> {
        while self.bit_count < n {
            let Some(b) = self.read_byte()? else {
                return Err(ZipError::InvalidArchive(
                    "unexpected end of deflate stream".to_owned(),
                ));
            };
            self.bits |= u64::from(b) << self.bit_count;
            self.bit_count += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u8) -> Result<u32, ZipError> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure_bits(n)?;
        let mask = (1u64 << n) - 1;
        let val = (self.bits & mask) as u32;
        self.bits >>= n;
        self.bit_count -= n;
        Ok(val)
    }

    fn align_to_byte(&mut self) {
        let discard = self.bit_count % 8;
        self.bits >>= discard;
        self.bit_count -= discard;
    }

    fn read_exact_aligned(&mut self, dst: &mut [u8]) -> Result<(), ZipError> {
        let mut idx = 0;
        while idx < dst.len() && self.bit_count >= 8 {
            dst[idx] = (self.bits & 0xff) as u8;
            self.bits >>= 8;
            self.bit_count -= 8;
            idx += 1;
        }
        while idx < dst.len() {
            let buffered = self.len - self.pos;
            if buffered > 0 {
                let take = buffered.min(dst.len() - idx);
                dst[idx..idx + take].copy_from_slice(&self.buf[self.pos..self.pos + take]);
                self.pos += take;
                idx += take;
            } else {
                self.len = self.reader.read(&mut self.buf)?;
                self.pos = 0;
                if self.len == 0 {
                    return Err(ZipError::InvalidArchive(
                        "unexpected end of stored deflate block".to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }
}

struct HuffmanTree {
    counts: [u16; MAX_HUFFMAN_BITS + 1],
    symbols: Vec<u16>,
    min_len: usize,
    max_len: usize,
}

impl HuffmanTree {
    fn from_lengths(lengths: &[u8]) -> Result<Self, ZipError> {
        let mut counts = [0u16; MAX_HUFFMAN_BITS + 1];
        let mut max_len = 0usize;
        let mut min_len = MAX_HUFFMAN_BITS + 1;
        for &len in lengths {
            let l = usize::from(len);
            if l > MAX_HUFFMAN_BITS {
                return Err(ZipError::InvalidArchive(
                    "invalid deflate Huffman code length".to_owned(),
                ));
            }
            if l > 0 {
                counts[l] += 1;
                max_len = max_len.max(l);
                min_len = min_len.min(l);
            }
        }
        if max_len == 0 {
            return Ok(Self {
                counts,
                symbols: Vec::new(),
                min_len: 0,
                max_len: 0,
            });
        }

        let mut left = 1i32;
        for &c in &counts[1..=max_len] {
            left <<= 1;
            left -= i32::from(c);
            if left < 0 {
                return Err(ZipError::InvalidArchive(
                    "oversubscribed deflate Huffman tree".to_owned(),
                ));
            }
        }

        let mut offsets = [0u16; MAX_HUFFMAN_BITS + 1];
        for bits in 1..MAX_HUFFMAN_BITS {
            offsets[bits + 1] = offsets[bits] + counts[bits];
        }
        let total: usize = counts.iter().map(|&c| usize::from(c)).sum();
        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            let l = usize::from(len);
            if l != 0 {
                let slot = usize::from(offsets[l]);
                symbols[slot] = sym as u16;
                offsets[l] += 1;
            }
        }

        Ok(Self {
            counts,
            symbols,
            min_len,
            max_len,
        })
    }

    fn decode<R: Read>(&self, br: &mut BitReader<R>) -> Result<u16, ZipError> {
        if self.max_len == 0 {
            return Err(ZipError::InvalidArchive(
                "attempted decode on empty deflate Huffman tree".to_owned(),
            ));
        }
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..=self.max_len {
            let bit = br.read_bits(1)? as i32;
            code = (code << 1) | bit;
            let count = i32::from(self.counts[len]);
            if len >= self.min_len && code - count < first {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first = (first + count) << 1;
        }
        Err(ZipError::InvalidArchive(
            "invalid deflate Huffman code".to_owned(),
        ))
    }
}

fn fixed_trees() -> (HuffmanTree, HuffmanTree) {
    let mut lit_lengths = [0u8; 288];
    lit_lengths[0..=143].fill(8);
    lit_lengths[144..=255].fill(9);
    lit_lengths[256..=279].fill(7);
    lit_lengths[280..=287].fill(8);
    let dist_lengths = [5u8; 32];
    (
        HuffmanTree::from_lengths(&lit_lengths).expect("fixed lit tree"),
        HuffmanTree::from_lengths(&dist_lengths).expect("fixed dist tree"),
    )
}

fn dynamic_trees<R: Read>(br: &mut BitReader<R>) -> Result<(HuffmanTree, HuffmanTree), ZipError> {
    let hlit = br.read_bits(5)? as usize + 257;
    let hdist = br.read_bits(5)? as usize + 1;
    let hclen = br.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err(ZipError::InvalidArchive(
            "deflate dynamic table sizes out of range".to_owned(),
        ));
    }

    let mut code_lengths = [0u8; 19];
    for &idx in &CODE_LENGTH_ORDER[..hclen] {
        code_lengths[idx] = br.read_bits(3)? as u8;
    }
    let code_tree = HuffmanTree::from_lengths(&code_lengths)?;

    let total = hlit + hdist;
    let mut lengths = vec![0u8; total];
    let mut idx = 0usize;
    while idx < total {
        let sym = code_tree.decode(br)?;
        match sym {
            0..=15 => {
                lengths[idx] = sym as u8;
                idx += 1;
            }
            16 => {
                if idx == 0 {
                    return Err(ZipError::InvalidArchive(
                        "invalid deflate code length repeat".to_owned(),
                    ));
                }
                let prev = lengths[idx - 1];
                let repeat = br.read_bits(2)? as usize + 3;
                if idx + repeat > total {
                    return Err(ZipError::InvalidArchive(
                        "deflate code lengths overflow table".to_owned(),
                    ));
                }
                lengths[idx..idx + repeat].fill(prev);
                idx += repeat;
            }
            17 => {
                let repeat = br.read_bits(3)? as usize + 3;
                if idx + repeat > total {
                    return Err(ZipError::InvalidArchive(
                        "deflate code lengths overflow table".to_owned(),
                    ));
                }
                lengths[idx..idx + repeat].fill(0);
                idx += repeat;
            }
            18 => {
                let repeat = br.read_bits(7)? as usize + 11;
                if idx + repeat > total {
                    return Err(ZipError::InvalidArchive(
                        "deflate code lengths overflow table".to_owned(),
                    ));
                }
                lengths[idx..idx + repeat].fill(0);
                idx += repeat;
            }
            _ => {
                return Err(ZipError::InvalidArchive(
                    "invalid deflate code length symbol".to_owned(),
                ));
            }
        }
    }

    let lit_tree = HuffmanTree::from_lengths(&lengths[..hlit])?;
    let dist_tree = HuffmanTree::from_lengths(&lengths[hlit..])?;
    Ok((lit_tree, dist_tree))
}

struct WindowFlusher<'a, 'b, W: Write> {
    window: [u8; DEFLATE_WINDOW_SIZE],
    cursor: usize,
    total_written: usize,
    pending: Vec<u8>,
    sink: &'a mut VerifiedSink<'b, W>,
}

impl<'a, 'b, W: Write> WindowFlusher<'a, 'b, W> {
    fn new(sink: &'a mut VerifiedSink<'b, W>) -> Self {
        Self {
            window: [0u8; DEFLATE_WINDOW_SIZE],
            cursor: 0,
            total_written: 0,
            pending: Vec::with_capacity(8192),
            sink,
        }
    }

    fn push_byte(&mut self, b: u8) -> Result<(), ZipError> {
        self.window[self.cursor] = b;
        self.cursor = (self.cursor + 1) & (DEFLATE_WINDOW_SIZE - 1);
        self.total_written = self.total_written.saturating_add(1);
        self.pending.push(b);
        if self.pending.len() >= 8192 {
            self.flush()?;
        }
        Ok(())
    }

    fn push_slice(&mut self, bytes: &[u8]) -> Result<(), ZipError> {
        for &b in bytes {
            self.push_byte(b)?;
        }
        Ok(())
    }

    fn copy_back(&mut self, distance: usize, length: usize) -> Result<(), ZipError> {
        if distance == 0 || distance > DEFLATE_WINDOW_SIZE || distance > self.total_written {
            return Err(ZipError::InvalidArchive(
                "deflate back-reference distance out of range".to_owned(),
            ));
        }
        for _ in 0..length {
            let src_idx =
                (self.cursor + DEFLATE_WINDOW_SIZE - distance) & (DEFLATE_WINDOW_SIZE - 1);
            let b = self.window[src_idx];
            self.push_byte(b)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), ZipError> {
        if !self.pending.is_empty() {
            self.sink.write_chunk(&self.pending)?;
            self.pending.clear();
        }
        Ok(())
    }
}

pub(super) fn inflate_deflate<R: Read, W: Write>(
    reader: R,
    sink: &mut VerifiedSink<'_, W>,
) -> Result<(), ZipError> {
    let mut br = BitReader::new(reader);
    let mut out = WindowFlusher::new(sink);

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                br.align_to_byte();
                let mut hdr = [0u8; 4];
                br.read_exact_aligned(&mut hdr)?;
                let len = u16::from_le_bytes([hdr[0], hdr[1]]);
                let nlen = u16::from_le_bytes([hdr[2], hdr[3]]);
                if len != !nlen {
                    return Err(ZipError::InvalidArchive(
                        "deflate stored block length complement mismatch".to_owned(),
                    ));
                }
                let mut block = vec![0u8; usize::from(len)];
                br.read_exact_aligned(&mut block)?;
                out.push_slice(&block)?;
            }
            1 | 2 => {
                let (lit_tree, dist_tree) = if btype == 1 {
                    fixed_trees()
                } else {
                    dynamic_trees(&mut br)?
                };
                loop {
                    let sym = lit_tree.decode(&mut br)?;
                    match sym {
                        0..=255 => out.push_byte(sym as u8)?,
                        256 => break,
                        257..=285 => {
                            let len_idx = usize::from(sym - 257);
                            let length = usize::from(LENGTH_BASE[len_idx])
                                + br.read_bits(LENGTH_EXTRA[len_idx])? as usize;
                            let dist_sym = dist_tree.decode(&mut br)? as usize;
                            if dist_sym >= DIST_BASE.len() {
                                return Err(ZipError::InvalidArchive(
                                    "invalid deflate distance code".to_owned(),
                                ));
                            }
                            let distance = usize::from(DIST_BASE[dist_sym])
                                + br.read_bits(DIST_EXTRA[dist_sym])? as usize;
                            out.copy_back(distance, length)?;
                        }
                        _ => {
                            return Err(ZipError::InvalidArchive(
                                "invalid deflate literal/length code".to_owned(),
                            ));
                        }
                    }
                }
            }
            _ => {
                return Err(ZipError::InvalidArchive(
                    "invalid deflate block type".to_owned(),
                ));
            }
        }
        out.flush()?;
        if bfinal != 0 {
            break;
        }
    }
    Ok(())
}
