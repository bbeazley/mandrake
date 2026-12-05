use std::sync::OnceLock;

use crate::MovError;
use crate::bits::BitReader;

use super::tables::{HCB_SF, SPECTRAL_CODEBOOKS};

const ROOT_BITS: u32 = 8;
const ROOT_SIZE: usize = 1 << ROOT_BITS;

#[derive(Clone, Copy)]
struct LutEntry {
    value: u16,
    bits: u8,
}

pub struct HuffmanTable {
    lut: [LutEntry; ROOT_SIZE],
    nodes: Vec<[i16; 2]>,
}

impl HuffmanTable {
    fn from_packed(packed: &[u32]) -> Self {
        let mut lut = [LutEntry { value: 0, bits: 0 }; ROOT_SIZE];
        let mut nodes: Vec<[i16; 2]> = Vec::new();
        let mut has_subtree = [false; ROOT_SIZE];

        for (symbol, &entry) in packed.iter().enumerate() {
            let bits = entry & 0x1f;
            let code = entry >> 5;
            debug_assert!((1..=19).contains(&bits));

            if bits <= ROOT_BITS {
                let shift = ROOT_BITS - bits;
                let base = (code << shift) as usize;
                let count = 1usize << shift;
                for slot in &mut lut[base..base + count] {
                    *slot = LutEntry {
                        value: symbol as u16,
                        bits: bits as u8,
                    };
                }
            } else {
                let prefix = (code >> (bits - ROOT_BITS)) as usize;
                let mut node_idx = if has_subtree[prefix] {
                    lut[prefix].value as usize
                } else {
                    let idx = nodes.len();
                    nodes.push([0, 0]);
                    lut[prefix] = LutEntry {
                        value: idx as u16,
                        bits: 0,
                    };
                    has_subtree[prefix] = true;
                    idx
                };

                let rem = bits - ROOT_BITS;
                for b in (0..rem).rev() {
                    let bit = ((code >> b) & 1) as usize;
                    if b == 0 {
                        nodes[node_idx][bit] = !(symbol as i16);
                    } else {
                        let next = nodes[node_idx][bit];
                        if next == 0 {
                            let idx = nodes.len();
                            nodes.push([0, 0]);
                            nodes[node_idx][bit] = idx as i16;
                            node_idx = idx;
                        } else {
                            node_idx = next as usize;
                        }
                    }
                }
            }
        }

        Self { lut, nodes }
    }

    #[inline]
    pub fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, MovError> {
        let peek = reader.peek_bits_padded(ROOT_BITS) as usize;
        let entry = self.lut[peek];
        if entry.bits != 0 {
            reader.skip_bits(entry.bits as usize)?;
            return Ok(entry.value);
        }
        reader.skip_bits(ROOT_BITS as usize)?;
        let mut node_idx = entry.value as usize;
        loop {
            let bit = usize::from(reader.read_bit()?);
            let next = self
                .nodes
                .get(node_idx)
                .ok_or(MovError::Corrupt("invalid huffman node"))?[bit];
            if next < 0 {
                return Ok((!next) as u16);
            }
            if next == 0 {
                return Err(MovError::Corrupt("invalid huffman code"));
            }
            node_idx = next as usize;
        }
    }
}

pub struct Codebooks {
    pub sf: HuffmanTable,
    pub spectral: [HuffmanTable; 11],
}

pub fn codebooks() -> &'static Codebooks {
    static INSTANCE: OnceLock<Codebooks> = OnceLock::new();
    INSTANCE.get_or_init(|| Codebooks {
        sf: HuffmanTable::from_packed(&HCB_SF),
        spectral: std::array::from_fn(|i| HuffmanTable::from_packed(SPECTRAL_CODEBOOKS[i])),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verify_codebook(packed: &[u32], table: &HuffmanTable) {
        let mut max_bits = 0u32;
        for &entry in packed {
            max_bits = max_bits.max(entry & 0x1f);
        }
        let kraft: u64 = packed
            .iter()
            .map(|&entry| 1u64 << (max_bits - (entry & 0x1f)))
            .sum();
        assert_eq!(kraft, 1u64 << max_bits);

        for (expected, &entry) in packed.iter().enumerate() {
            let bits = entry & 0x1f;
            let code = entry >> 5;
            let shifted = (code as u64) << (32 - bits);
            let bytes = (shifted as u32).to_be_bytes();
            let mut reader = BitReader::new(&bytes);
            let decoded = table.decode(&mut reader).unwrap();
            assert_eq!(decoded as usize, expected);
            assert_eq!(reader.bit_pos(), bits as usize);
        }
    }

    #[test]
    fn all_iso_codebooks_roundtrip_and_satisfy_kraft() {
        let cb = codebooks();
        verify_codebook(&HCB_SF, &cb.sf);
        for (i, packed) in SPECTRAL_CODEBOOKS.iter().enumerate() {
            verify_codebook(packed, &cb.spectral[i]);
        }
    }
}
