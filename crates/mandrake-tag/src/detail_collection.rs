use std::collections::HashMap;
use std::sync::Arc;

use mandrake_common::M2Error;

use crate::collection::{CollectionTag, HueChange, rgb_to_hsv};
pub use crate::crc::myth_crc32;
use crate::header::decode_c_string;

const DETAIL_COLLECTION_HEADER_SIZE: usize = 0x40;
const DETAIL_BITMAP_REF_SIZE: usize = 0x80;
const DETAIL_HUE_CHANGE_SIZE: usize = 0x80;
const DETAIL_BITMAP_HEADER_SIZE: usize = 0x34;
const MAX_BITMAPS_PER_COLLECTION: usize = 0x4000;
const MAX_DETAIL_CANDIDATES: usize = 32;
const MAX_BITMAP_DIM: i16 = 4096;
const MAX_DETAIL_BITMAP_PIXELS: usize = (MAX_BITMAP_DIM as usize) * (MAX_BITMAP_DIM as usize);
const MAX_DETAIL_COLLECTION_PIXELS: usize = 128 * 1024 * 1024;
const COLLECTION_HEADER_SIZE: usize = 0x140;

const FLAG_PROMOTE_HUE_CHANGES: u32 = 0x02;
const FLAG_HAS_HUE_CHANGES: u32 = 0x04;
const BITMAP_FLAG_EXTENDED_ENCODING: u16 = 0x4000;
const BITMAP_FLAG_NO_ROW_TABLE: u16 = 0x0020;

const EXT_ENCODING_TABLE: [i32; 4] = [-1, 14, 11, 12];
const ENCODING_RGBA_32: i32 = 11;
const ENCODING_RGB_24: i32 = 12;
const ENCODING_COMPRESSED_RGBA: i32 = 14;

struct ParsedDetailBitmap<'a> {
    width: u16,
    height: u16,
    bpr: i16,
    encoding: i32,
    pixel_count: usize,
    payload: &'a [u8],
}

fn max_compressed_rgba_pixels(payload_len: usize) -> usize {
    (payload_len / 2)
        .saturating_mul(256)
        .saturating_add((payload_len % 2) * 255)
}

fn validate_raw_payload(
    payload_len: usize,
    width: usize,
    height: usize,
    bpr: i16,
    bytes_per_pixel: usize,
    index: usize,
) -> Result<(), M2Error> {
    let row_bytes = width
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| M2Error::TagParse(format!("d256: bitmap {index} row size overflow")))?;
    let stride = if bpr > 0 { bpr as usize } else { row_bytes };
    let min_bytes = (height - 1)
        .checked_mul(stride)
        .and_then(|v| v.checked_add(row_bytes))
        .ok_or_else(|| M2Error::TagParse(format!("d256: bitmap {index} payload size overflow")))?;
    if payload_len < min_bytes {
        return Err(M2Error::TagParse(format!(
            "d256: bitmap {index} truncated payload ({payload_len} < {min_bytes} bytes)"
        )));
    }
    Ok(())
}

fn parse_detail_bitmap_header<'a>(
    data: &'a [u8],
    bref: &DetailBitmapRef,
    index: usize,
) -> Result<ParsedDetailBitmap<'a>, M2Error> {
    let start = DETAIL_COLLECTION_HEADER_SIZE
        .checked_add(bref.data_offset as usize)
        .ok_or_else(|| M2Error::TagParse("d256: bitmap offset overflow".into()))?;
    let end = start
        .checked_add(bref.data_size as usize)
        .ok_or_else(|| M2Error::TagParse("d256: bitmap end overflow".into()))?;
    let raw = data
        .get(start..end)
        .ok_or_else(|| M2Error::TagParse(format!("d256: bitmap {index} data out of bounds")))?;
    if raw.len() < DETAIL_BITMAP_HEADER_SIZE {
        return Err(M2Error::TagParse(format!(
            "d256: bitmap {index} shorter than header"
        )));
    }
    let width_i16 = i16::from_be_bytes([raw[0x00], raw[0x01]]);
    let height_i16 = i16::from_be_bytes([raw[0x02], raw[0x03]]);
    let bpr = i16::from_be_bytes([raw[0x04], raw[0x05]]);
    let flags = u16::from_be_bytes([raw[0x06], raw[0x07]]);
    let raw_enc = u16::from_be_bytes([raw[0x10], raw[0x11]]);
    if width_i16 <= 0
        || width_i16 > MAX_BITMAP_DIM
        || height_i16 <= 0
        || height_i16 > MAX_BITMAP_DIM
    {
        return Err(M2Error::TagParse(format!(
            "d256: bitmap {index} invalid dimensions {width_i16}x{height_i16}"
        )));
    }
    let width = width_i16 as u16;
    let height = height_i16 as u16;
    let wu = usize::from(width);
    let hu = usize::from(height);
    let pixel_count = wu
        .checked_mul(hu)
        .filter(|&p| p <= MAX_DETAIL_BITMAP_PIXELS && p.checked_mul(4).is_some())
        .ok_or_else(|| {
            M2Error::TagParse(format!(
                "d256: bitmap {index} dimensions {width}x{height} exceed maximum"
            ))
        })?;
    let hdr_size = if flags & BITMAP_FLAG_NO_ROW_TABLE != 0 {
        DETAIL_BITMAP_HEADER_SIZE
    } else {
        0x30 + hu * 4
    };
    let payload = raw
        .get(hdr_size..)
        .ok_or_else(|| M2Error::TagParse(format!("d256: bitmap {index} missing payload")))?;
    let encoding = if flags & BITMAP_FLAG_EXTENDED_ENCODING != 0 {
        *EXT_ENCODING_TABLE
            .get(usize::from(raw_enc))
            .ok_or_else(|| {
                M2Error::TagParse(format!("d256: unsupported extended encoding {raw_enc}"))
            })?
    } else {
        i32::from(raw_enc)
    };

    match encoding {
        ENCODING_COMPRESSED_RGBA => {
            if payload.is_empty() || max_compressed_rgba_pixels(payload.len()) < pixel_count {
                return Err(M2Error::TagParse(format!(
                    "d256: bitmap {index} compressed payload ({} bytes) too short for {width}x{height}",
                    payload.len()
                )));
            }
        }
        ENCODING_RGBA_32 => validate_raw_payload(payload.len(), wu, hu, bpr, 4, index)?,
        ENCODING_RGB_24 => validate_raw_payload(payload.len(), wu, hu, bpr, 3, index)?,
        other => {
            return Err(M2Error::TagParse(format!(
                "d256: unsupported bitmap encoding {other}"
            )));
        }
    }

    Ok(ParsedDetailBitmap {
        width,
        height,
        bpr,
        encoding,
        pixel_count,
        payload,
    })
}

pub fn collection_bitmap_identities(coll_bytes: &[u8]) -> Vec<(u32, u32)> {
    if coll_bytes.len() < COLLECTION_HEADER_SIZE {
        return Vec::new();
    }
    let bitmap_count = i32::from_be_bytes([
        coll_bytes[0x60],
        coll_bytes[0x61],
        coll_bytes[0x62],
        coll_bytes[0x63],
    ]);
    let bitmap_refs_off = i32::from_be_bytes([
        coll_bytes[0x64],
        coll_bytes[0x65],
        coll_bytes[0x66],
        coll_bytes[0x67],
    ]);
    if bitmap_count <= 0 || bitmap_refs_off < 0 {
        return Vec::new();
    }
    let count = (bitmap_count as usize).min(MAX_BITMAPS_PER_COLLECTION);
    let Some(refs_start) = COLLECTION_HEADER_SIZE.checked_add(bitmap_refs_off as usize) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let Some(ro) = refs_start.checked_add(i * 0x80) else {
            out.push((0, 0));
            continue;
        };
        if ro + 0x50 > coll_bytes.len() {
            out.push((0, 0));
            continue;
        }
        let boff = i32::from_be_bytes([
            coll_bytes[ro + 0x40],
            coll_bytes[ro + 0x41],
            coll_bytes[ro + 0x42],
            coll_bytes[ro + 0x43],
        ]);
        let bsize = i32::from_be_bytes([
            coll_bytes[ro + 0x44],
            coll_bytes[ro + 0x45],
            coll_bytes[ro + 0x46],
            coll_bytes[ro + 0x47],
        ]);
        let orig_dims = u32::from_be_bytes([
            coll_bytes[ro + 0x4c],
            coll_bytes[ro + 0x4d],
            coll_bytes[ro + 0x4e],
            coll_bytes[ro + 0x4f],
        ]);
        if boff < 0 || bsize <= 0 {
            out.push((0, orig_dims));
            continue;
        }
        let Some(bmp_pos) = COLLECTION_HEADER_SIZE.checked_add(boff as usize) else {
            out.push((0, orig_dims));
            continue;
        };
        let Some(bmp_end) = bmp_pos.checked_add(bsize as usize) else {
            out.push((0, orig_dims));
            continue;
        };
        if bmp_pos + 8 > coll_bytes.len() || bmp_end > coll_bytes.len() {
            out.push((0, orig_dims));
            continue;
        }
        let h =
            i16::from_be_bytes([coll_bytes[bmp_pos + 2], coll_bytes[bmp_pos + 3]]).max(0) as usize;
        let flags = u16::from_be_bytes([coll_bytes[bmp_pos + 6], coll_bytes[bmp_pos + 7]]);
        let hdr_size = if flags & BITMAP_FLAG_NO_ROW_TABLE != 0 {
            DETAIL_BITMAP_HEADER_SIZE
        } else {
            0x30 + h * 4
        };
        let Some(px_start) = bmp_pos.checked_add(hdr_size) else {
            out.push((0, orig_dims));
            continue;
        };
        if px_start > bmp_end {
            out.push((0, orig_dims));
            continue;
        }
        let crc = myth_crc32(&coll_bytes[px_start..bmp_end]);
        out.push((crc, orig_dims));
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailBitmapRef {
    pub name: String,
    pub data_offset: u32,
    pub data_size: u32,
    pub hd_width: u16,
    pub hd_height: u16,
    pub orig_crc: u32,
    pub orig_reg_x: i16,
    pub orig_reg_y: i16,
    pub hd_reg_x: i16,
    pub hd_reg_y: i16,
    pub scale: u32,
    pub orig_dimensions: u32,
    pub flags: u16,
}

impl DetailBitmapRef {
    pub fn world_size_ratio(&self, orig_w: u16, orig_h: u16, hd_w: u16, hd_h: u16) -> [f32; 2] {
        if self.scale == 0 {
            return [1.0, 1.0];
        }
        let scale = self.scale as f32 / 65536.0;
        [
            f32::from(hd_w) * scale / f32::from(orig_w.max(1)),
            f32::from(hd_h) * scale / f32::from(orig_h.max(1)),
        ]
    }

    pub fn hd_registration_point(
        &self,
        frame_reg_x: i16,
        frame_reg_y: i16,
        orig_w: u16,
        orig_h: u16,
        hd_w: u16,
        hd_h: u16,
    ) -> (i16, i16) {
        if self.scale == 0 {
            let ox = (f64::from(frame_reg_x) * f64::from(hd_w) / f64::from(orig_w.max(1))).round()
                as i16;
            let oy = (f64::from(frame_reg_y) * f64::from(hd_h) / f64::from(orig_h.max(1))).round()
                as i16;
            return (ox, oy);
        }
        if frame_reg_x == self.orig_reg_x && frame_reg_y == self.orig_reg_y {
            return (self.hd_reg_x, self.hd_reg_y);
        }
        let scale = i64::from(self.scale);
        let dx = i64::from(frame_reg_x) - i64::from(self.orig_reg_x);
        let dy = i64::from(frame_reg_y) - i64::from(self.orig_reg_y);
        let rx = i64::from(self.hd_reg_x) + (dx * 65536) / scale;
        let ry = i64::from(self.hd_reg_y) + (dy * 65536) / scale;
        (
            rx.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16,
            ry.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailHueChange {
    pub hue_range: (u16, u16),
    pub min_saturation: u16,
    pub base_hue: u16,
    pub flags: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailBitmap {
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HueSlot {
    pub mode: u8,
    pub invert_mask: u8,
    pub base_hue: u8,
    pub target_hue: u8,
    pub target_sat: u16,
    pub target_val: u16,
}

#[derive(Debug, Clone)]
pub struct DetailCollection {
    pub flags: u32,
    pub bitmaps: Vec<DetailBitmapRef>,
    pub hue_changes: Vec<DetailHueChange>,
    pub hue_mask: u16,
    data: Arc<[u8]>,
}

#[derive(Debug, Clone)]
pub struct BoundDetailCollection {
    details: Vec<DetailCollection>,
    by_coll_bitmap: Vec<Option<(usize, usize)>>,
}

impl DetailCollection {
    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        if data.len() < DETAIL_COLLECTION_HEADER_SIZE {
            return Err(M2Error::TagParse(
                "d256: tag shorter than 64-byte header".into(),
            ));
        }
        let be_u32 =
            |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let be_i32 =
            |at: usize| i32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);

        let mut flags = be_u32(0x00);
        let bitmap_count = be_i32(0x08);
        let bitmap_refs_offset = be_i32(0x0c);
        let bitmap_refs_size = be_i32(0x10);
        let hue_count = be_i32(0x34);
        let hue_offset = be_i32(0x38);
        let hue_size = be_i32(0x3c);

        if bitmap_count < 0 || bitmap_count as usize > MAX_BITMAPS_PER_COLLECTION {
            return Err(M2Error::TagParse(format!(
                "d256: invalid bitmap count {bitmap_count}"
            )));
        }
        let bcount = bitmap_count as usize;
        let mut bitmaps = Vec::with_capacity(bcount);
        if bcount > 0 {
            if bitmap_refs_offset < 0 || bitmap_refs_size < 0 {
                return Err(M2Error::TagParse(
                    "d256: negative bitmap reference offset or size".into(),
                ));
            }
            let refs_start = DETAIL_COLLECTION_HEADER_SIZE
                .checked_add(bitmap_refs_offset as usize)
                .ok_or_else(|| M2Error::TagParse("d256: bitmap ref offset overflow".into()))?;
            let needed = bcount
                .checked_mul(DETAIL_BITMAP_REF_SIZE)
                .ok_or_else(|| M2Error::TagParse("d256: bitmap ref size overflow".into()))?;
            let refs_end = refs_start
                .checked_add(needed)
                .ok_or_else(|| M2Error::TagParse("d256: bitmap ref end overflow".into()))?;
            if refs_end > data.len() || (bitmap_refs_size as usize) < needed {
                return Err(M2Error::TagParse(
                    "d256: bitmap reference table truncated".into(),
                ));
            }
            for i in 0..bcount {
                let ro = refs_start + i * DETAIL_BITMAP_REF_SIZE;
                bitmaps.push(DetailBitmapRef {
                    name: decode_c_string(&data[ro..ro + 0x40]),
                    data_offset: be_u32(ro + 0x40),
                    data_size: be_u32(ro + 0x44),
                    hd_width: u16::from_be_bytes([data[ro + 0x50], data[ro + 0x51]]),
                    hd_height: u16::from_be_bytes([data[ro + 0x52], data[ro + 0x53]]),
                    orig_crc: be_u32(ro + 0x54),
                    orig_reg_x: i16::from_be_bytes([data[ro + 0x58], data[ro + 0x59]]),
                    orig_reg_y: i16::from_be_bytes([data[ro + 0x5a], data[ro + 0x5b]]),
                    hd_reg_x: i16::from_be_bytes([data[ro + 0x5c], data[ro + 0x5d]]),
                    hd_reg_y: i16::from_be_bytes([data[ro + 0x5e], data[ro + 0x5f]]),
                    scale: be_u32(ro + 0x60),
                    orig_dimensions: be_u32(ro + 0x64),
                    flags: u16::from_be_bytes([data[ro + 0x68], data[ro + 0x69]]),
                });
            }
            let mut total_pixels = 0usize;
            for (i, bref) in bitmaps.iter().enumerate() {
                let parsed = parse_detail_bitmap_header(data, bref, i)?;
                total_pixels = total_pixels
                    .checked_add(parsed.pixel_count)
                    .filter(|&t| t <= MAX_DETAIL_COLLECTION_PIXELS)
                    .ok_or_else(|| {
                        M2Error::TagParse(format!(
                            "d256: bitmap {i} exceeds maximum collection pixel budget"
                        ))
                    })?;
            }
        }

        let mut hue_changes = Vec::new();
        if flags & FLAG_HAS_HUE_CHANGES != 0
            && hue_count > 0
            && hue_offset >= 0
            && hue_size > 0
            && (hue_size as usize) / (hue_count as usize) == DETAIL_HUE_CHANGE_SIZE
            && (hue_size as usize).is_multiple_of(hue_count as usize)
        {
            let hcount = hue_count as usize;
            let hstart = DETAIL_COLLECTION_HEADER_SIZE
                .checked_add(hue_offset as usize)
                .ok_or_else(|| M2Error::TagParse("d256: hue change offset overflow".into()))?;
            let hend = hstart
                .checked_add(hue_size as usize)
                .ok_or_else(|| M2Error::TagParse("d256: hue change end overflow".into()))?;
            if hend > data.len() {
                return Err(M2Error::TagParse("d256: hue change table truncated".into()));
            }
            hue_changes.reserve(hcount);
            for i in 0..hcount {
                let ho = hstart + i * DETAIL_HUE_CHANGE_SIZE;
                let mut hflags = u16::from_be_bytes([data[ho + 0x68], data[ho + 0x69]]);
                if flags & FLAG_PROMOTE_HUE_CHANGES != 0 && hflags & 3 != 0 {
                    hflags |= 4;
                }
                hue_changes.push(DetailHueChange {
                    hue_range: (
                        u16::from_be_bytes([data[ho + 0x40], data[ho + 0x41]]),
                        u16::from_be_bytes([data[ho + 0x42], data[ho + 0x43]]),
                    ),
                    min_saturation: u16::from_be_bytes([data[ho + 0x64], data[ho + 0x65]]),
                    base_hue: u16::from_be_bytes([data[ho + 0x66], data[ho + 0x67]]),
                    flags: hflags,
                });
            }
        }
        flags &= !FLAG_PROMOTE_HUE_CHANGES;

        let mut hue_mask = 0u16;
        for (i, hc) in hue_changes.iter().take(16).enumerate() {
            if hc.flags & 4 != 0 {
                hue_mask |= 1u16 << i;
            }
        }

        Ok(Self {
            flags,
            bitmaps,
            hue_changes,
            hue_mask,
            data: Arc::from(data),
        })
    }

    pub fn is_valid_for(&self, coll: &CollectionTag) -> bool {
        if self.flags & FLAG_HAS_HUE_CHANGES == 0 {
            return true;
        }
        if self.hue_changes.len() != coll.hue_changes.len() {
            return false;
        }
        self.hue_changes
            .iter()
            .zip(&coll.hue_changes)
            .all(|(d, c)| d.hue_range == c.hue_range && d.min_saturation == c.min_saturation)
    }

    pub fn bind_to_collection(
        &self,
        coll: &CollectionTag,
        coll_bytes: &[u8],
    ) -> Option<BoundDetailCollection> {
        BoundDetailCollection::bind_many(std::slice::from_ref(self), coll, coll_bytes)
    }

    pub fn decode_bitmap(
        &self,
        index: usize,
        coll_hue_changes: &[HueChange],
        target_colors: Option<&[[u16; 4]]>,
    ) -> Result<DetailBitmap, M2Error> {
        let bref = self
            .bitmaps
            .get(index)
            .ok_or_else(|| M2Error::TagParse(format!("d256: bitmap index {index} out of range")))?;
        let parsed = parse_detail_bitmap_header(&self.data, bref, index)?;
        let width = parsed.width;
        let height = parsed.height;

        let rgba = match parsed.encoding {
            ENCODING_COMPRESSED_RGBA => {
                let slots = build_hue_slots(self.hue_mask, coll_hue_changes, target_colors);
                decode_compressed_rgba(
                    parsed.payload,
                    usize::from(width),
                    usize::from(height),
                    &slots,
                )
            }
            ENCODING_RGBA_32 => decode_bgra32(
                parsed.payload,
                usize::from(width),
                usize::from(height),
                parsed.bpr,
            ),
            ENCODING_RGB_24 => decode_rgb24(
                parsed.payload,
                usize::from(width),
                usize::from(height),
                parsed.bpr,
            ),
            other => {
                return Err(M2Error::TagParse(format!(
                    "d256: unsupported bitmap encoding {other}"
                )));
            }
        };

        Ok(DetailBitmap {
            width,
            height,
            rgba,
        })
    }
}

impl BoundDetailCollection {
    pub fn bind_many(
        candidates: &[DetailCollection],
        coll: &CollectionTag,
        coll_bytes: &[u8],
    ) -> Option<Self> {
        let identities = collection_bitmap_identities(coll_bytes);
        if identities.is_empty() {
            return None;
        }
        let valid: Vec<DetailCollection> = candidates
            .iter()
            .take(MAX_DETAIL_CANDIDATES)
            .filter(|d| d.is_valid_for(coll))
            .cloned()
            .collect();
        if valid.is_empty() {
            return None;
        }
        let mut lookup: HashMap<(u32, u32), (usize, usize)> = HashMap::new();
        for (detail_idx, detail) in valid.iter().enumerate() {
            for (bmp_idx, bref) in detail.bitmaps.iter().enumerate() {
                if bref.flags & 1 == 0 {
                    lookup
                        .entry((bref.orig_crc, bref.orig_dimensions))
                        .or_insert((detail_idx, bmp_idx));
                }
            }
        }
        let mut matched = 0usize;
        let mut by_coll_bitmap: Vec<Option<(usize, usize)>> = identities
            .into_iter()
            .map(|id| {
                let found = lookup.get(&id).copied();
                if found.is_some() {
                    matched += 1;
                }
                found
            })
            .collect();
        if matched == 0 {
            return None;
        }
        let mut used = vec![false; valid.len()];
        for &(detail_idx, _) in by_coll_bitmap.iter().flatten() {
            used[detail_idx] = true;
        }
        let mut remap = vec![0usize; valid.len()];
        let mut details = Vec::new();
        for (old_idx, detail) in valid.into_iter().enumerate() {
            if used[old_idx] {
                remap[old_idx] = details.len();
                details.push(detail);
            }
        }
        for slot in by_coll_bitmap.iter_mut().flatten() {
            slot.0 = remap[slot.0];
        }
        Some(Self {
            details,
            by_coll_bitmap,
        })
    }

    pub fn matched_count(&self) -> usize {
        self.by_coll_bitmap.iter().filter(|x| x.is_some()).count()
    }

    pub fn has_bitmap(&self, coll_bitmap_index: usize) -> bool {
        self.bitmap_ref(coll_bitmap_index).is_some()
    }

    pub fn bitmap_ref(&self, coll_bitmap_index: usize) -> Option<&DetailBitmapRef> {
        let (detail_idx, bmp_idx) = self
            .by_coll_bitmap
            .get(coll_bitmap_index)
            .copied()
            .flatten()?;
        self.details[detail_idx].bitmaps.get(bmp_idx)
    }

    pub fn decode_for_bitmap(
        &self,
        coll_bitmap_index: usize,
        coll_hue_changes: &[HueChange],
        target_colors: Option<&[[u16; 4]]>,
    ) -> Option<DetailBitmap> {
        let (detail_idx, bmp_idx) = self
            .by_coll_bitmap
            .get(coll_bitmap_index)
            .copied()
            .flatten()?;
        self.details[detail_idx]
            .decode_bitmap(bmp_idx, coll_hue_changes, target_colors)
            .ok()
    }
}

pub fn build_hue_slots(
    hue_mask: u16,
    coll_hue_changes: &[HueChange],
    target_colors: Option<&[[u16; 4]]>,
) -> [HueSlot; 8] {
    let mut slots = [HueSlot::default(); 8];
    let Some(colors) = target_colors else {
        return slots;
    };
    for (i, (hc, color)) in coll_hue_changes.iter().zip(colors).take(8).enumerate() {
        let c_flags = color[3];
        let mode = if c_flags & 4 != 0 {
            0
        } else if (hue_mask >> i) & 1 != 0 {
            3
        } else {
            1
        };
        let hsv = rgb_to_hsv([color[0], color[1], color[2]]);
        slots[i] = HueSlot {
            mode,
            invert_mask: if c_flags & 1 != 0 { 0xff } else { 0x00 },
            base_hue: (hc.base_hue >> 8) as u8,
            target_hue: (hsv[0] >> 8) as u8,
            target_sat: hsv[1],
            target_val: hsv[2],
        };
    }
    slots
}

pub fn decode_hsv_pixel(raw: u32, slot: &HueSlot) -> u32 {
    let mut h = (raw >> 16) & 0xff;
    let mut v = (raw >> 8) & 0xff;
    let mut s = raw & 0xff;
    if slot.mode & 1 != 0 {
        let v_scaled = (u32::from(slot.target_val) * v) >> 16;
        if slot.mode & 2 != 0 {
            let diff = v_scaled as i32 - v as i32;
            v = (v as i32 + ((diff * s as i32) >> 8)) as u32;
        } else {
            v = v_scaled;
        }
        s = (u32::from(slot.target_sat) * s) >> 16;
        let inv = slot.invert_mask as i8 as i32;
        let shifted =
            ((h as i32 - i32::from(slot.base_hue)) ^ inv) + (i32::from(slot.target_hue) - inv);
        h = (shifted as u32) & 0xff;
    }

    let h6 = h.wrapping_mul(0x0006_0606);
    let sector = h6 >> 24;
    let inv_ramp = (sector & 1).wrapping_sub(1);
    let f = (inv_ramp ^ h6) & 0x00ff_ffff;
    let sat_f = ((f.wrapping_mul(s)) >> 8) & 0x00ff_0000;
    let packed = (sat_f | s) ^ 0x00ff_00ff;
    let prod = packed.wrapping_mul(v);
    let mid = prod >> 24;
    let low = (prod >> 8) & 0xff;

    // Sector-indexed bit shifts place (mid, max, low) into 0x00RRGGBB channels.
    let shift = sector * 5;
    let s_mid = (0x0104_0208u32 >> shift) & 0x1f;
    let s_max = (0x2000_2110u32 >> shift) & 0x1f;
    let s_low = (0x1088_4000u32 >> shift) & 0x1f;
    (mid << s_mid) | (v << s_max) | (low << s_low)
}

fn read_u24_le(data: &[u8], pos: usize) -> u32 {
    let b0 = data.get(pos).copied().unwrap_or(0);
    let b1 = data.get(pos + 1).copied().unwrap_or(0);
    let b2 = data.get(pos + 2).copied().unwrap_or(0);
    u32::from(b0) | (u32::from(b1) << 8) | (u32::from(b2) << 16)
}

fn decode_color_sample(
    stream: &[u8],
    pos: usize,
    hc_idx: u8,
    slots: &[HueSlot; 8],
) -> (u32, usize) {
    let raw1 = read_u24_le(stream, pos);
    let mut c1 = if hc_idx == 0 {
        raw1
    } else {
        decode_hsv_pixel(raw1, &slots[(hc_idx - 1) as usize])
    };
    if raw1 & 1 == 0 {
        return (c1, 3);
    }
    let raw2 = read_u24_le(stream, pos + 3);
    let b6 = stream.get(pos + 6).copied().unwrap_or(0);
    let blend = u32::from(b6 & 0x1f) << 2;
    let hc2 = b6 >> 5;
    let c2 = if hc2 == 0 {
        raw2
    } else {
        decode_hsv_pixel(raw2, &slots[(hc2 - 1) as usize])
    };
    let rb1 = c1 & 0x00ff_00ff;
    let rb2 = c2 & 0x00ff_00ff;
    let rb = rb1.wrapping_add((rb2.wrapping_sub(rb1).wrapping_mul(blend)) >> 8) & 0x00ff_00ff;
    let g1 = c1 & 0x0000_ff00;
    let g2 = c2 & 0x0000_ff00;
    let g = g1.wrapping_add((g2.wrapping_sub(g1).wrapping_mul(blend)) >> 8) & 0x0000_ff00;
    c1 = rb | g;
    (c1, 7)
}

fn bgra_u32_to_rgba_bytes(bgra: u32, alpha: u8) -> [u8; 4] {
    let b = (bgra & 0xff) as u8;
    let g = ((bgra >> 8) & 0xff) as u8;
    let r = ((bgra >> 16) & 0xff) as u8;
    [r, g, b, alpha]
}

fn decode_compressed_rgba(
    stream: &[u8],
    width: usize,
    height: usize,
    slots: &[HueSlot; 8],
) -> Vec<u8> {
    let total = width.saturating_mul(height);
    let mut out = vec![0u8; total * 4];
    let mut px_idx = 0usize;
    let mut pos = 0usize;
    let mut prev: u8 = 0;

    while px_idx < total && pos < stream.len() {
        if prev.wrapping_add(1) & 0x1e == 0 {
            let run = usize::from(stream[pos]);
            pos += 1;
            if run != 0 {
                let count = run.min(total - px_idx);
                if prev & 0x1f == 0x1f {
                    let hc_idx = prev >> 5;
                    for _ in 0..count {
                        let (bgr, step) = decode_color_sample(stream, pos, hc_idx, slots);
                        pos += step;
                        let dst = px_idx * 4;
                        out[dst..dst + 4].copy_from_slice(&bgra_u32_to_rgba_bytes(bgr, 0xff));
                        px_idx += 1;
                    }
                } else {
                    px_idx += count;
                }
            }
            prev = 1;
            continue;
        }

        let hdr = stream[pos];
        pos += 1;
        prev = hdr;
        let alpha5 = hdr & 0x1f;
        if alpha5 == 0 {
            px_idx += 1;
            continue;
        }
        let alpha8 = ((u32::from(alpha5) * 0x41d) >> 7) as u8;
        let hc_idx = hdr >> 5;
        let (bgr, step) = decode_color_sample(stream, pos, hc_idx, slots);
        pos += step;
        let scale = u32::from(alpha8) + 1;
        let rb = (((bgr & 0x00ff_00ff) * scale) & 0xff00_ff00) >> 8;
        let g = (((bgr & 0x0000_ff00) * scale) & 0x00ff_0000) >> 8;
        let premul = rb | g;
        let dst = px_idx * 4;
        out[dst..dst + 4].copy_from_slice(&bgra_u32_to_rgba_bytes(premul, alpha8));
        px_idx += 1;
    }

    out
}

fn decode_bgra32(payload: &[u8], width: usize, height: usize, bpr: i16) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let stride = if bpr > 0 { bpr as usize } else { width * 4 };
    for y in 0..height {
        let src_row = y * stride;
        let dst_row = y * width * 4;
        for x in 0..width {
            let s = src_row + x * 4;
            let d = dst_row + x * 4;
            if s + 4 <= payload.len() {
                out[d] = payload[s + 2];
                out[d + 1] = payload[s + 1];
                out[d + 2] = payload[s];
                out[d + 3] = payload[s + 3];
            }
        }
    }
    out
}

fn decode_rgb24(payload: &[u8], width: usize, height: usize, bpr: i16) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let stride = if bpr > 0 { bpr as usize } else { width * 3 };
    for y in 0..height {
        let src_row = y * stride;
        let dst_row = y * width * 4;
        for x in 0..width {
            let s = src_row + x * 3;
            let d = dst_row + x * 4;
            if s + 3 <= payload.len() {
                out[d] = payload[s];
                out[d + 1] = payload[s + 1];
                out[d + 2] = payload[s + 2];
                out[d + 3] = 0xff;
            }
        }
    }
    out
}
