use std::collections::HashMap;

use mandrake_common::sha256::{sha256, sha256_hex};

use crate::half::f32_to_f16;

use super::{
    BLOCK_SPECS, LAST_CONV_OUT, LAST_CONV_USED_OUT, RES_BLOCKS, RIFE46_M2RW_SHA256,
    RIFE46_PKL_SHA256,
};

const M2RW_MAGIC: &[u8; 4] = b"M2RW";
const M2RW_VERSION: u16 = 1;
const M2RW_FLAGS: u16 = 0;

#[derive(Clone)]
pub(super) struct ConvLayerWeights {
    pub(super) in_c: usize,
    pub(super) out_c: usize,
    /// Packed f16 pairs in layout `[oc, ky, kx, ic_pair]`.
    pub(super) weights_f16_packed: Vec<u32>,
    /// `[bias[0..out_c]]` or `[bias[0..out_c], beta[0..out_c]]` when `has_beta`.
    pub(super) bias_and_beta: Vec<f32>,
}

#[derive(Clone)]
pub(super) struct LastConvWeights {
    pub(super) in_c: usize,
    /// Packed f16 pairs in layout `[ct_oc (0..20), ky (0..4), kx (0..4), ic_pair]`.
    pub(super) weights_f16_packed: Vec<u32>,
    pub(super) bias: Vec<f32>,
}

#[derive(Clone)]
pub(super) struct BlockWeights {
    pub(super) conv0_0: ConvLayerWeights,
    pub(super) conv0_1: ConvLayerWeights,
    pub(super) res: Vec<ConvLayerWeights>,
    pub(super) lastconv: LastConvWeights,
}

#[derive(Clone)]
pub struct Rife46Weights {
    pub(super) blocks: Vec<BlockWeights>,
}

fn pack_conv3x3_f32(w: &[f32], out_c: usize, in_c: usize) -> Vec<u32> {
    let pairs = in_c.div_ceil(2);
    let mut packed = Vec::with_capacity(out_c * 9 * pairs);
    for oc in 0..out_c {
        for ky in 0..3 {
            for kx in 0..3 {
                for p in 0..pairs {
                    let ic0 = p * 2;
                    let v0 = w[((oc * in_c + ic0) * 3 + ky) * 3 + kx];
                    let v1 = if ic0 + 1 < in_c {
                        w[((oc * in_c + ic0 + 1) * 3 + ky) * 3 + kx]
                    } else {
                        0.0
                    };
                    let h0 = u32::from(f32_to_f16(v0));
                    let h1 = u32::from(f32_to_f16(v1));
                    packed.push(h0 | (h1 << 16));
                }
            }
        }
    }
    packed
}

fn pack_conv_transpose_f32(w: &[f32], in_c: usize) -> Vec<u32> {
    let pairs = in_c / 2;
    let mut packed = Vec::with_capacity(LAST_CONV_USED_OUT * 16 * pairs);
    for ct_oc in 0..LAST_CONV_USED_OUT {
        for ky in 0..4 {
            for kx in 0..4 {
                for p in 0..pairs {
                    let ic0 = p * 2;
                    let v0 = w[((ic0 * LAST_CONV_OUT + ct_oc) * 4 + ky) * 4 + kx];
                    let v1 = w[(((ic0 + 1) * LAST_CONV_OUT + ct_oc) * 4 + ky) * 4 + kx];
                    let h0 = u32::from(f32_to_f16(v0));
                    let h1 = u32::from(f32_to_f16(v1));
                    packed.push(h0 | (h1 << 16));
                }
            }
        }
    }
    packed
}

fn parse_stored_zip(data: &[u8]) -> Result<HashMap<String, &[u8]>, String> {
    if data.len() < 22 {
        return Err("zip file too small".into());
    }
    let search_start = data.len().saturating_sub(65557);
    let eocd_pos = (search_start..=data.len() - 22)
        .rev()
        .find(|&p| {
            u32::from_le_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]) == 0x0605_4b50
        })
        .ok_or("missing zip EOCD")?;

    let entry_count = u16::from_le_bytes([data[eocd_pos + 10], data[eocd_pos + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        data[eocd_pos + 12],
        data[eocd_pos + 13],
        data[eocd_pos + 14],
        data[eocd_pos + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        data[eocd_pos + 16],
        data[eocd_pos + 17],
        data[eocd_pos + 18],
        data[eocd_pos + 19],
    ]) as usize;

    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or("zip central directory overflow")?;
    if cd_end > data.len() {
        return Err("truncated zip central directory".into());
    }

    let mut entries = HashMap::with_capacity(entry_count);
    let mut o = cd_offset;
    for _ in 0..entry_count {
        if o + 46 > cd_end {
            return Err("truncated zip central directory entry".into());
        }
        let sig = u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
        if sig != 0x0201_4b50 {
            return Err(format!("unexpected zip CD signature {sig:#x}"));
        }
        let method = u16::from_le_bytes([data[o + 10], data[o + 11]]);
        if method != 0 {
            return Err(format!("unsupported zip compression method {method}"));
        }
        let comp_size =
            u32::from_le_bytes([data[o + 20], data[o + 21], data[o + 22], data[o + 23]]) as usize;
        let name_len = u16::from_le_bytes([data[o + 28], data[o + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[o + 30], data[o + 31]]) as usize;
        let comment_len = u16::from_le_bytes([data[o + 32], data[o + 33]]) as usize;
        let local_off =
            u32::from_le_bytes([data[o + 42], data[o + 43], data[o + 44], data[o + 45]]) as usize;

        let name_start = o + 46;
        let name_end = name_start
            .checked_add(name_len)
            .ok_or("zip name overflow")?;
        if name_end > cd_end {
            return Err("truncated zip entry name".into());
        }
        let name = std::str::from_utf8(&data[name_start..name_end])
            .map_err(|_| "non-utf8 zip entry name")?;

        if local_off + 30 > data.len() {
            return Err("truncated zip local header".into());
        }
        let lsig = u32::from_le_bytes([
            data[local_off],
            data[local_off + 1],
            data[local_off + 2],
            data[local_off + 3],
        ]);
        if lsig != 0x0403_4b50 {
            return Err(format!("unexpected zip local signature {lsig:#x}"));
        }
        let l_name_len = u16::from_le_bytes([data[local_off + 26], data[local_off + 27]]) as usize;
        let l_extra_len = u16::from_le_bytes([data[local_off + 28], data[local_off + 29]]) as usize;
        let data_start = local_off
            .checked_add(30)
            .and_then(|v| v.checked_add(l_name_len))
            .and_then(|v| v.checked_add(l_extra_len))
            .ok_or("zip local header overflow")?;
        let data_end = data_start
            .checked_add(comp_size)
            .ok_or("zip data overflow")?;
        if data_end > data.len() {
            return Err("truncated zip entry data".into());
        }
        entries.insert(name.to_string(), &data[data_start..data_end]);
        o = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .ok_or("zip CD advance overflow")?;
    }
    Ok(entries)
}

/// Extracts `(tensor_name -> storage_id)` from PyTorch's `archive/data.pkl` without executing any
/// pickle opcodes.
fn parse_pytorch_pickle_index(pkl: &[u8]) -> Result<HashMap<String, String>, String> {
    let mut map = HashMap::new();
    let mut cur_tensor: Option<String> = None;
    let mut i = 0usize;
    while i < pkl.len() {
        let op = pkl[i];
        i += 1;
        match op {
            0x80 | 0x4b | 0x68 | 0x71 => {
                i = i.checked_add(1).ok_or("pickle overflow")?;
            }
            0x4d => {
                i = i.checked_add(2).ok_or("pickle overflow")?;
            }
            0x4a | 0x6a | 0x72 => {
                i = i.checked_add(4).ok_or("pickle overflow")?;
            }
            0x58 => {
                if i + 4 > pkl.len() {
                    return Err("truncated BINUNICODE".into());
                }
                let len = u32::from_le_bytes([pkl[i], pkl[i + 1], pkl[i + 2], pkl[i + 3]]) as usize;
                i += 4;
                let end = i.checked_add(len).ok_or("BINUNICODE overflow")?;
                if end > pkl.len() {
                    return Err("truncated BINUNICODE payload".into());
                }
                let s = std::str::from_utf8(&pkl[i..end]).map_err(|_| "invalid utf8 in pickle")?;
                i = end;
                if s.starts_with("module.") {
                    cur_tensor = Some(s.to_string());
                } else if !s.is_empty()
                    && s.bytes().all(|b| b.is_ascii_digit())
                    && let Some(name) = cur_tensor.take()
                {
                    map.insert(name, s.to_string());
                }
            }
            0x8c => {
                if i >= pkl.len() {
                    return Err("truncated SHORT_BINUNICODE".into());
                }
                let len = pkl[i] as usize;
                i += 1;
                let end = i.checked_add(len).ok_or("SHORT_BINUNICODE overflow")?;
                if end > pkl.len() {
                    return Err("truncated SHORT_BINUNICODE payload".into());
                }
                let s = std::str::from_utf8(&pkl[i..end]).map_err(|_| "invalid utf8 in pickle")?;
                i = end;
                if s.starts_with("module.") {
                    cur_tensor = Some(s.to_string());
                } else if !s.is_empty()
                    && s.bytes().all(|b| b.is_ascii_digit())
                    && let Some(name) = cur_tensor.take()
                {
                    map.insert(name, s.to_string());
                }
            }
            0x63 => {
                for _ in 0..2 {
                    let nl = pkl[i..]
                        .iter()
                        .position(|&b| b == b'\n')
                        .ok_or("unterminated GLOBAL")?;
                    i += nl + 1;
                }
            }
            0x2e => break,
            0x28 | 0x29 | 0x74 | 0x85 | 0x86 | 0x87 | 0x52 | 0x51 | 0x88 | 0x89 | 0x4e | 0x75
            | 0x62 | 0x7d | 0x5d | 0x73 | 0x61 | 0x65 => {}
            other => {
                return Err(format!("unsupported pickle opcode {other:#x} at {}", i - 1));
            }
        }
    }
    Ok(map)
}

fn read_f32_slice(bytes: &[u8], expected: usize, name: &str) -> Result<Vec<f32>, String> {
    if bytes.len() != expected * 4 {
        return Err(format!(
            "tensor {name}: expected {} bytes, got {}",
            expected * 4,
            bytes.len()
        ));
    }
    let mut out = Vec::with_capacity(expected);
    for chunk in bytes.as_chunks::<4>().0 {
        out.push(f32::from_le_bytes(*chunk));
    }
    Ok(out)
}

impl Rife46Weights {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.starts_with(M2RW_MAGIC) {
            Self::from_m2rw(bytes)
        } else {
            Self::from_pytorch_pkl(bytes)
        }
    }

    pub fn from_pytorch_pkl(bytes: &[u8]) -> Result<Self, String> {
        let digest = sha256_hex(bytes);
        if digest != RIFE46_PKL_SHA256 {
            return Err(format!(
                "RIFE v4.6 weights SHA-256 mismatch: expected {RIFE46_PKL_SHA256}, got {digest}"
            ));
        }
        let zip = parse_stored_zip(bytes)?;
        let pkl = zip
            .get("archive/data.pkl")
            .ok_or("missing archive/data.pkl in weights")?;
        let index = parse_pytorch_pickle_index(pkl)?;

        let get_tensor = |name: &str, expected: usize| -> Result<Vec<f32>, String> {
            let sid = index
                .get(name)
                .ok_or_else(|| format!("missing tensor {name} in weights"))?;
            let path = format!("archive/data/{sid}");
            let raw = zip
                .get(&path)
                .ok_or_else(|| format!("missing storage {path} for {name}"))?;
            read_f32_slice(raw, expected, name)
        };

        let mut blocks = Vec::with_capacity(4);
        for (bi, &(in_planes, c, _)) in BLOCK_SPECS.iter().enumerate() {
            let w0 = get_tensor(
                &format!("module.block{bi}.conv0.0.0.weight"),
                (c / 2) * in_planes * 9,
            )?;
            let b0 = get_tensor(&format!("module.block{bi}.conv0.0.0.bias"), c / 2)?;
            let conv0_0 = ConvLayerWeights {
                in_c: in_planes,
                out_c: c / 2,
                weights_f16_packed: pack_conv3x3_f32(&w0, c / 2, in_planes),
                bias_and_beta: b0,
            };

            let w1 = get_tensor(
                &format!("module.block{bi}.conv0.1.0.weight"),
                c * (c / 2) * 9,
            )?;
            let b1 = get_tensor(&format!("module.block{bi}.conv0.1.0.bias"), c)?;
            let conv0_1 = ConvLayerWeights {
                in_c: c / 2,
                out_c: c,
                weights_f16_packed: pack_conv3x3_f32(&w1, c, c / 2),
                bias_and_beta: b1,
            };

            let mut res = Vec::with_capacity(RES_BLOCKS);
            for ri in 0..RES_BLOCKS {
                let wr = get_tensor(
                    &format!("module.block{bi}.convblock.{ri}.conv.weight"),
                    c * c * 9,
                )?;
                let mut br = get_tensor(&format!("module.block{bi}.convblock.{ri}.conv.bias"), c)?;
                let beta = get_tensor(&format!("module.block{bi}.convblock.{ri}.beta"), c)?;
                br.extend_from_slice(&beta);
                res.push(ConvLayerWeights {
                    in_c: c,
                    out_c: c,
                    weights_f16_packed: pack_conv3x3_f32(&wr, c, c),
                    bias_and_beta: br,
                });
            }

            let wl = get_tensor(
                &format!("module.block{bi}.lastconv.0.weight"),
                c * LAST_CONV_OUT * 16,
            )?;
            let bl = get_tensor(&format!("module.block{bi}.lastconv.0.bias"), LAST_CONV_OUT)?;
            let lastconv = LastConvWeights {
                in_c: c,
                weights_f16_packed: pack_conv_transpose_f32(&wl, c),
                bias: bl[..LAST_CONV_USED_OUT].to_vec(),
            };

            blocks.push(BlockWeights {
                conv0_0,
                conv0_1,
                res,
                lastconv,
            });
        }

        Ok(Self { blocks })
    }

    pub fn to_m2rw(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(11 * 1024 * 1024);
        let write_conv = |buf: &mut Vec<u8>, l: &ConvLayerWeights| {
            for &u in &l.weights_f16_packed {
                buf.extend_from_slice(&u.to_le_bytes());
            }
            for &f in &l.bias_and_beta {
                buf.extend_from_slice(&f.to_le_bytes());
            }
        };
        for b in &self.blocks {
            write_conv(&mut payload, &b.conv0_0);
            write_conv(&mut payload, &b.conv0_1);
            for r in &b.res {
                write_conv(&mut payload, r);
            }
            for &u in &b.lastconv.weights_f16_packed {
                payload.extend_from_slice(&u.to_le_bytes());
            }
            for &f in &b.lastconv.bias {
                payload.extend_from_slice(&f.to_le_bytes());
            }
        }
        let payload_hash = sha256(&payload);
        let mut out = Vec::with_capacity(40 + payload.len());
        out.extend_from_slice(M2RW_MAGIC);
        out.extend_from_slice(&M2RW_VERSION.to_le_bytes());
        out.extend_from_slice(&M2RW_FLAGS.to_le_bytes());
        out.extend_from_slice(&payload_hash);
        out.extend_from_slice(&payload);
        out
    }

    pub fn from_m2rw(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 40 || &bytes[0..4] != M2RW_MAGIC {
            return Err("not an M2RW weights file".into());
        }
        // The pinned full-file digest authenticates both the header and the entire payload.
        let file_digest = sha256_hex(bytes);
        if file_digest != RIFE46_M2RW_SHA256 {
            return Err(format!(
                "M2RW weights SHA-256 mismatch: expected {RIFE46_M2RW_SHA256}, got {file_digest}"
            ));
        }
        let ver = u16::from_le_bytes([bytes[4], bytes[5]]);
        let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
        if ver != M2RW_VERSION || flags != M2RW_FLAGS {
            return Err(format!("unsupported M2RW version {ver} flags {flags}"));
        }
        let payload = &bytes[40..];

        let mut o = 0usize;
        let read_u32s = |o: &mut usize, n: usize| -> Result<Vec<u32>, String> {
            let end = o.checked_add(n * 4).ok_or("M2RW overflow")?;
            let slice = payload.get(*o..end).ok_or("truncated M2RW weights")?;
            *o = end;
            Ok(slice
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect())
        };
        let read_f32s = |o: &mut usize, n: usize| -> Result<Vec<f32>, String> {
            let end = o.checked_add(n * 4).ok_or("M2RW overflow")?;
            let slice = payload.get(*o..end).ok_or("truncated M2RW biases")?;
            *o = end;
            Ok(slice
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect())
        };

        let mut blocks = Vec::with_capacity(4);
        for &(in_planes, c, _) in &BLOCK_SPECS {
            let conv0_0 = ConvLayerWeights {
                in_c: in_planes,
                out_c: c / 2,
                weights_f16_packed: read_u32s(&mut o, (c / 2) * 9 * in_planes.div_ceil(2))?,
                bias_and_beta: read_f32s(&mut o, c / 2)?,
            };
            let conv0_1 = ConvLayerWeights {
                in_c: c / 2,
                out_c: c,
                weights_f16_packed: read_u32s(&mut o, c * 9 * (c / 2).div_ceil(2))?,
                bias_and_beta: read_f32s(&mut o, c)?,
            };
            let mut res = Vec::with_capacity(RES_BLOCKS);
            for _ in 0..RES_BLOCKS {
                res.push(ConvLayerWeights {
                    in_c: c,
                    out_c: c,
                    weights_f16_packed: read_u32s(&mut o, c * 9 * c.div_ceil(2))?,
                    bias_and_beta: read_f32s(&mut o, c * 2)?,
                });
            }
            let lastconv = LastConvWeights {
                in_c: c,
                weights_f16_packed: read_u32s(&mut o, LAST_CONV_USED_OUT * 16 * (c / 2))?,
                bias: read_f32s(&mut o, LAST_CONV_USED_OUT)?,
            };
            blocks.push(BlockWeights {
                conv0_0,
                conv0_1,
                res,
                lastconv,
            });
        }
        if o != payload.len() {
            return Err(format!(
                "M2RW trailing bytes: consumed {o}, payload {}",
                payload.len()
            ));
        }
        Ok(Self { blocks })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkl_to_m2rw_roundtrip_when_weights_present() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let pkl_path = std::path::PathBuf::from(home).join(".cache/myth2-rife/flownet_v4.6.pkl");
        let Ok(pkl_bytes) = std::fs::read(&pkl_path) else {
            return;
        };
        let w = Rife46Weights::from_pytorch_pkl(&pkl_bytes).expect("parse pkl");
        let m2rw = w.to_m2rw();
        assert_eq!(sha256_hex(&m2rw), RIFE46_M2RW_SHA256);
        let w2 = Rife46Weights::from_m2rw(&m2rw).expect("parse m2rw");
        assert_eq!(w.blocks.len(), w2.blocks.len());
        assert_eq!(
            w.blocks[0].conv0_0.weights_f16_packed,
            w2.blocks[0].conv0_0.weights_f16_packed
        );
    }
}
