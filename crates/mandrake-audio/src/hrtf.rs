//! Pure-Rust sample-rate-adaptive binaural HRTF spatializer driven by measured
//! MIT Media Lab KEMAR diffuse-field equalized HRIRs.
//!
//! Each direction resolves via spherical bilinear interpolation over the symmetric
//! half-sphere (`0°..=180°` azimuth across 14 elevations `-40°..=+90°`) into:
//! - **Measured onset-aligned minimum-phase HRIR pairs** resampled cleanly to the
//!   active device sample rate and convolved with zero-allocation block crossfading.
//! - **Measured fractional ITD** on the contralateral ear with linear fractional
//!   interpolation and per-sample exponential slew.

use std::f32::consts::FRAC_PI_2;
use std::f64::consts::PI as F64_PI;
use std::sync::{Arc, OnceLock};

use crate::device3d::{Listener3d, relative_angles};

static KEMAR_COMPACT_BIN: &[u8] = include_bytes!("../data/kemar_compact.bin");

const MAGIC: &[u8; 4] = b"MKHR";
const FORMAT_VERSION: u16 = 1;
const BASE_SAMPLE_RATE: u32 = 44_100;
const EXPECTED_ELEV_COUNT: usize = 14;
const EXPECTED_TOTAL_POSITIONS: usize = 368;
const HEADER_BYTES: usize = 28;
const RING_DESC_BYTES: usize = 8;

const DEFAULT_SAMPLE_RATE: u32 = 48_000;
const MIN_SAMPLE_RATE: u32 = 8_000;
const MAX_SAMPLE_RATE: u32 = 384_000;
const SLEW_TAU_SECS: f32 = 0.012;
const FADE_SECS: f32 = 0.002;
const MIN_FADE_SAMPLES: usize = 32;
const MAX_FADE_SAMPLES: usize = 128;
const ANTI_DENORMAL: f32 = 1e-18;

const RTS_DOWNWARD_EL_SCALE: f32 = 0.45;
const MIN_KEMAR_EL_DEG: f32 = -40.0;
const MAX_KEMAR_EL_DEG: f32 = 90.0;

#[inline]
fn sanitize_sample_rate(sample_rate: u32) -> u32 {
    if sample_rate == 0 {
        DEFAULT_SAMPLE_RATE
    } else {
        sample_rate.clamp(MIN_SAMPLE_RATE, MAX_SAMPLE_RATE)
    }
}

#[inline]
fn slew_alpha(sample_rate: u32) -> f32 {
    1.0 - (-1.0 / (SLEW_TAU_SECS * sample_rate as f32)).exp()
}

#[inline]
fn fade_len_for_rate(sample_rate: u32) -> usize {
    ((FADE_SECS * sample_rate as f32).round() as usize).clamp(MIN_FADE_SAMPLES, MAX_FADE_SAMPLES)
}

#[inline]
fn flush_state(v: f32) -> f32 {
    if !v.is_finite() || v.abs() < ANTI_DENORMAL {
        0.0
    } else {
        v
    }
}

/// Compress steep downward RTS camera elevations so ground battles below Myth's overhead
/// observer camera stay in the horizontal binaural sweet spot instead of collapsing straight
/// beneath the head.
#[inline]
pub(crate) fn project_rts_elevation(elevation: f32) -> f32 {
    if !elevation.is_finite() {
        return 0.0;
    }
    let projected = if elevation < 0.0 {
        elevation * RTS_DOWNWARD_EL_SCALE
    } else {
        elevation
    };
    projected.clamp(MIN_KEMAR_EL_DEG.to_radians(), FRAC_PI_2)
}

fn fnv1a_32(data: &[u8]) -> u32 {
    let mut hash = 0x811C_9DC5_u32;
    for &b in data {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

#[derive(Debug, Clone, Copy)]
struct KemarRing {
    full_az_count: usize,
    stored_az_count: usize,
    first_pos_index: usize,
}

#[derive(Debug)]
struct KemarRaw {
    sample_rate: u32,
    taps: usize,
    rings: Vec<KemarRing>,
    itd_samples: Vec<f32>,
    ipsi_taps: Vec<f32>,
    contra_taps: Vec<f32>,
}

impl KemarRaw {
    fn get() -> &'static Self {
        static RAW: OnceLock<KemarRaw> = OnceLock::new();
        RAW.get_or_init(|| Self::parse(KEMAR_COMPACT_BIN))
    }

    fn parse(bytes: &[u8]) -> Self {
        assert!(
            bytes.len() >= HEADER_BYTES,
            "kemar_compact.bin truncated header"
        );
        assert_eq!(&bytes[0..4], MAGIC, "kemar_compact.bin invalid magic");
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        assert_eq!(
            version, FORMAT_VERSION,
            "unsupported kemar_compact.bin version"
        );
        let sample_rate = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        assert_eq!(sample_rate, BASE_SAMPLE_RATE, "unexpected KEMAR base rate");
        let taps = u16::from_le_bytes([bytes[12], bytes[13]]) as usize;
        let elev_count = u16::from_le_bytes([bytes[14], bytes[15]]) as usize;
        let total_positions = u16::from_le_bytes([bytes[16], bytes[17]]) as usize;
        let tap_scale = f32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        let expected_checksum = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);

        assert!(taps > 0, "KEMAR tap count must be non-zero");
        assert_eq!(elev_count, EXPECTED_ELEV_COUNT);
        assert_eq!(total_positions, EXPECTED_TOTAL_POSITIONS);
        assert!(tap_scale.is_finite() && tap_scale > 0.0);

        let payload = &bytes[HEADER_BYTES..];
        let entry_bytes = 2 + 2 * taps * 2;
        let expected_payload = elev_count * RING_DESC_BYTES + total_positions * entry_bytes;
        assert_eq!(
            payload.len(),
            expected_payload,
            "kemar_compact.bin length mismatch"
        );
        assert_eq!(
            fnv1a_32(payload),
            expected_checksum,
            "kemar_compact.bin checksum mismatch"
        );

        let mut offset = 0usize;
        let mut rings = Vec::with_capacity(elev_count);
        for i in 0..elev_count {
            let elev_deg = i16::from_le_bytes([payload[offset], payload[offset + 1]]);
            assert_eq!(
                elev_deg,
                -40 + (i as i16) * 10,
                "unexpected KEMAR ring elevation"
            );
            let full_az_count =
                u16::from_le_bytes([payload[offset + 2], payload[offset + 3]]) as usize;
            let stored_az_count =
                u16::from_le_bytes([payload[offset + 4], payload[offset + 5]]) as usize;
            let first_pos_index =
                u16::from_le_bytes([payload[offset + 6], payload[offset + 7]]) as usize;
            assert!(full_az_count > 0 && stored_az_count > 0);
            assert!(first_pos_index + stored_az_count <= total_positions);
            rings.push(KemarRing {
                full_az_count,
                stored_az_count,
                first_pos_index,
            });
            offset += RING_DESC_BYTES;
        }

        let mut itd_samples = Vec::with_capacity(total_positions);
        let mut ipsi_taps = Vec::with_capacity(total_positions * taps);
        let mut contra_taps = Vec::with_capacity(total_positions * taps);

        for _ in 0..total_positions {
            let itd_q8 = u16::from_le_bytes([payload[offset], payload[offset + 1]]);
            itd_samples.push(f32::from(itd_q8) / 256.0);
            offset += 2;
            for _ in 0..taps {
                let s = i16::from_le_bytes([payload[offset], payload[offset + 1]]);
                ipsi_taps.push(f32::from(s) * tap_scale);
                offset += 2;
            }
            for _ in 0..taps {
                let s = i16::from_le_bytes([payload[offset], payload[offset + 1]]);
                contra_taps.push(f32::from(s) * tap_scale);
                offset += 2;
            }
        }

        Self {
            sample_rate,
            taps,
            rings,
            itd_samples,
            ipsi_taps,
            contra_taps,
        }
    }
}

/// Resampled KEMAR HRIR lookup table shared across all channels at a given sample rate.
#[derive(Debug)]
pub(crate) struct KemarTable {
    sample_rate: u32,
    taps: usize,
    max_delay_samples: f32,
    rings: Vec<KemarRing>,
    itd_samples: Vec<f32>,
    ipsi_rev: Vec<f32>,
    contra_rev: Vec<f32>,
}

impl KemarTable {
    pub(crate) fn for_sample_rate(sample_rate: u32) -> Arc<Self> {
        let rate = sanitize_sample_rate(sample_rate);
        if rate == 44_100 {
            static TABLE_44K: OnceLock<Arc<KemarTable>> = OnceLock::new();
            return Arc::clone(TABLE_44K.get_or_init(|| Arc::new(Self::build(44_100))));
        }
        if rate == 48_000 {
            static TABLE_48K: OnceLock<Arc<KemarTable>> = OnceLock::new();
            return Arc::clone(TABLE_48K.get_or_init(|| Arc::new(Self::build(48_000))));
        }
        Arc::new(Self::build(rate))
    }

    fn build(sample_rate: u32) -> Self {
        let raw = KemarRaw::get();
        let total_positions = raw.itd_samples.len();

        if sample_rate == raw.sample_rate {
            let taps = raw.taps;
            let mut ipsi_rev = Vec::with_capacity(total_positions * taps);
            let mut contra_rev = Vec::with_capacity(total_positions * taps);
            for pos in 0..total_positions {
                let base = pos * taps;
                ipsi_rev.extend(raw.ipsi_taps[base..base + taps].iter().rev().copied());
                contra_rev.extend(raw.contra_taps[base..base + taps].iter().rev().copied());
            }
            let max_delay_samples = raw.itd_samples.iter().copied().fold(0.0_f32, f32::max);
            return Self {
                sample_rate,
                taps,
                max_delay_samples,
                rings: raw.rings.clone(),
                itd_samples: raw.itd_samples.clone(),
                ipsi_rev,
                contra_rev,
            };
        }

        let ratio = f64::from(sample_rate) / f64::from(raw.sample_rate);
        let cutoff = ratio.min(1.0) * 0.90;
        let half_lobes = 8.0 / ratio.min(1.0);
        // 4 input samples (~0.09 ms) pre-delay applied identically to both ears preserves the
        // causal onset's sinc pre-ringing during resampling while leaving ITD unchanged.
        let pre_in = 4.0_f64;
        let taps = (((raw.taps as f64 + pre_in) * ratio).ceil() as usize).clamp(16, 1024);

        let mut rows: Vec<(usize, Vec<f32>)> = Vec::with_capacity(taps);
        for m in 0..taps {
            let t = (m as f64) / ratio - pre_in;
            let k0 = ((t - half_lobes).floor().max(0.0)) as usize;
            let k1 = ((t + half_lobes).ceil() as isize).clamp(-1, (raw.taps - 1) as isize);
            let mut weights = Vec::new();
            if k1 >= k0 as isize {
                let k1 = k1 as usize;
                weights.reserve(k1 - k0 + 1);
                for k in k0..=k1 {
                    let d = t - k as f64;
                    let x = d * cutoff;
                    let sinc = if x.abs() < 1e-9 {
                        1.0
                    } else {
                        (F64_PI * x).sin() / (F64_PI * x)
                    };
                    let u = d / half_lobes;
                    let win = if u.abs() < 1.0 {
                        0.42 + 0.5 * (F64_PI * u).cos() + 0.08 * (2.0 * F64_PI * u).cos()
                    } else {
                        0.0
                    };
                    weights.push(((cutoff * sinc * win) / ratio) as f32);
                }
            }
            rows.push((k0, weights));
        }

        let mut ipsi_rev = vec![0.0_f32; total_positions * taps];
        let mut contra_rev = vec![0.0_f32; total_positions * taps];
        let mut itd_samples = Vec::with_capacity(total_positions);
        let mut max_delay_samples = 0.0_f32;

        for pos in 0..total_positions {
            let itd = raw.itd_samples[pos] * ratio as f32;
            max_delay_samples = max_delay_samples.max(itd);
            itd_samples.push(itd);

            let src_base = pos * raw.taps;
            let dst_base = pos * taps;
            let src_i = &raw.ipsi_taps[src_base..src_base + raw.taps];
            let src_c = &raw.contra_taps[src_base..src_base + raw.taps];

            for (m, (k0, weights)) in rows.iter().enumerate() {
                let rev_idx = dst_base + (taps - 1 - m);
                let mut si = 0.0_f32;
                let mut sc = 0.0_f32;
                for (offset, &w) in weights.iter().enumerate() {
                    let k = k0 + offset;
                    si += src_i[k] * w;
                    sc += src_c[k] * w;
                }
                ipsi_rev[rev_idx] = si;
                contra_rev[rev_idx] = sc;
            }
        }

        Self {
            sample_rate,
            taps,
            max_delay_samples,
            rings: raw.rings.clone(),
            itd_samples,
            ipsi_rev,
            contra_rev,
        }
    }

    #[cfg(test)]
    pub(crate) fn taps(&self) -> usize {
        self.taps
    }

    fn add_entry(
        &self,
        ring_idx: usize,
        full_idx: usize,
        weight: f32,
        out_l: &mut [f32],
        out_r: &mut [f32],
        signed_itd: &mut f32,
    ) {
        let ring = self.rings[ring_idx];
        let n = ring.full_az_count;
        let half = n / 2;
        if full_idx == 0 || (n.is_multiple_of(2) && full_idx == half) {
            let pos = ring.first_pos_index + full_idx;
            let start = pos * self.taps;
            let ipsi = &self.ipsi_rev[start..start + self.taps];
            for ((dl, dr), &h) in out_l.iter_mut().zip(out_r.iter_mut()).zip(ipsi) {
                let v = h * weight;
                *dl += v;
                *dr += v;
            }
        } else if full_idx <= half {
            // Positive azimuth is counterclockwise (left ear is ipsilateral, right is delayed).
            let pos = ring.first_pos_index + full_idx;
            let start = pos * self.taps;
            let ipsi = &self.ipsi_rev[start..start + self.taps];
            let contra = &self.contra_rev[start..start + self.taps];
            for ((dl, dr), (&hi, &hc)) in out_l
                .iter_mut()
                .zip(out_r.iter_mut())
                .zip(ipsi.iter().zip(contra))
            {
                *dl += hi * weight;
                *dr += hc * weight;
            }
            *signed_itd += self.itd_samples[pos] * weight;
        } else {
            let mirror = n - full_idx;
            debug_assert!(mirror < ring.stored_az_count);
            let pos = ring.first_pos_index + mirror;
            let start = pos * self.taps;
            let ipsi = &self.ipsi_rev[start..start + self.taps];
            let contra = &self.contra_rev[start..start + self.taps];
            for ((dl, dr), (&hi, &hc)) in out_l
                .iter_mut()
                .zip(out_r.iter_mut())
                .zip(ipsi.iter().zip(contra))
            {
                *dl += hc * weight;
                *dr += hi * weight;
            }
            *signed_itd -= self.itd_samples[pos] * weight;
        }
    }

    fn add_ring(
        &self,
        ring_idx: usize,
        az_deg: f32,
        weight: f32,
        out_l: &mut [f32],
        out_r: &mut [f32],
        signed_itd: &mut f32,
    ) {
        let n = self.rings[ring_idx].full_az_count;
        if n == 1 {
            self.add_entry(ring_idx, 0, weight, out_l, out_r, signed_itd);
            return;
        }
        let u = az_deg * (n as f32 / 360.0);
        let floor_u = u.floor();
        let k0 = (floor_u as usize) % n;
        let k1 = (k0 + 1) % n;
        let frac = (u - floor_u).clamp(0.0, 1.0);
        if frac <= 1e-6 {
            self.add_entry(ring_idx, k0, weight, out_l, out_r, signed_itd);
        } else if frac >= 1.0 - 1e-6 {
            self.add_entry(ring_idx, k1, weight, out_l, out_r, signed_itd);
        } else {
            self.add_entry(
                ring_idx,
                k0,
                (1.0 - frac) * weight,
                out_l,
                out_r,
                signed_itd,
            );
            self.add_entry(ring_idx, k1, frac * weight, out_l, out_r, signed_itd);
        }
    }

    fn lookup_into(
        &self,
        azimuth: f32,
        elevation: f32,
        out_l: &mut [f32],
        out_r: &mut [f32],
    ) -> (f32, f32) {
        let (az, el) = if azimuth.is_finite() && elevation.is_finite() {
            (azimuth, elevation)
        } else {
            (0.0, 0.0)
        };
        let el_deg = el.to_degrees().clamp(MIN_KEMAR_EL_DEG, MAX_KEMAR_EL_DEG);
        let az_deg = az.to_degrees().rem_euclid(360.0);

        let el_pos = ((el_deg - MIN_KEMAR_EL_DEG) / 10.0).clamp(0.0, 13.0);
        let e0 = (el_pos.floor() as usize).min(13);
        let e1 = (e0 + 1).min(13);
        let et = (el_pos - e0 as f32).clamp(0.0, 1.0);

        out_l.fill(0.0);
        out_r.fill(0.0);
        let mut signed_itd = 0.0_f32;

        if et <= 1e-6 || e0 == e1 {
            self.add_ring(e0, az_deg, 1.0, out_l, out_r, &mut signed_itd);
        } else if et >= 1.0 - 1e-6 {
            self.add_ring(e1, az_deg, 1.0, out_l, out_r, &mut signed_itd);
        } else {
            self.add_ring(e0, az_deg, 1.0 - et, out_l, out_r, &mut signed_itd);
            self.add_ring(e1, az_deg, et, out_l, out_r, &mut signed_itd);
        }

        if signed_itd >= 0.0 {
            (0.0, signed_itd)
        } else {
            (-signed_itd, 0.0)
        }
    }
}

#[inline]
fn dot_fir(a: &[f32], b: &[f32]) -> f32 {
    let mut s0 = 0.0_f32;
    let mut s1 = 0.0_f32;
    let mut s2 = 0.0_f32;
    let mut s3 = 0.0_f32;
    let (chunks_a, rem_a) = a.as_chunks::<4>();
    let (chunks_b, rem_b) = b.as_chunks::<4>();
    for (ca, cb) in chunks_a.iter().zip(chunks_b.iter()) {
        s0 += ca[0] * cb[0];
        s1 += ca[1] * cb[1];
        s2 += ca[2] * cb[2];
        s3 += ca[3] * cb[3];
    }
    let mut tail = 0.0_f32;
    for (&x, &y) in rem_a.iter().zip(rem_b.iter()) {
        tail += x * y;
    }
    (s0 + s1) + (s2 + s3) + tail
}

#[inline]
fn read_fractional_doubled(ring: &[f32], write_idx: usize, half_len: usize, delay: f32) -> f32 {
    let clamped = delay.clamp(0.0, (half_len - 2) as f32);
    let int_delay = clamped.floor() as usize;
    let frac = clamped - int_delay as f32;
    let idx = write_idx + half_len - int_delay;
    let s0 = ring[idx];
    let s1 = ring[idx - 1];
    s0 + (s1 - s0) * frac
}

/// Per-channel binaural HRTF FIR convolver and fractional-delay ITD state.
#[derive(Debug, Clone)]
pub struct ChannelHrtf {
    table: Arc<KemarTable>,
    sample_rate: u32,
    slew: f32,
    fade_len: usize,
    fade_pos: usize,
    hist: Vec<f32>,
    hist_len: usize,
    hist_mask: usize,
    hist_write: usize,
    delay_ring_l: Vec<f32>,
    delay_ring_r: Vec<f32>,
    delay_len: usize,
    delay_mask: usize,
    delay_write: usize,
    prev_l: Vec<f32>,
    prev_r: Vec<f32>,
    curr_l: Vec<f32>,
    curr_r: Vec<f32>,
    cur_delay_l: f32,
    cur_delay_r: f32,
    target_delay_l: f32,
    target_delay_r: f32,
    last_angles: Option<(f32, f32)>,
    initialized: bool,
    tail_remaining: usize,
}

impl Default for ChannelHrtf {
    fn default() -> Self {
        Self::new(DEFAULT_SAMPLE_RATE)
    }
}

impl ChannelHrtf {
    /// Create a new spatializer configured for `sample_rate` Hz.
    pub fn new(sample_rate: u32) -> Self {
        Self::with_table(KemarTable::for_sample_rate(sample_rate))
    }

    pub(crate) fn with_table(table: Arc<KemarTable>) -> Self {
        let sample_rate = table.sample_rate;
        let taps = table.taps;
        let hist_len = (taps + 4).next_power_of_two();
        let delay_len = (table.max_delay_samples.ceil() as usize + 4)
            .max(4)
            .next_power_of_two();
        let fade_len = fade_len_for_rate(sample_rate);
        let mut curr_l = vec![0.0_f32; taps];
        let mut curr_r = vec![0.0_f32; taps];
        let (target_delay_l, target_delay_r) =
            table.lookup_into(0.0, 0.0, &mut curr_l, &mut curr_r);
        let prev_l = curr_l.clone();
        let prev_r = curr_r.clone();
        Self {
            table,
            sample_rate,
            slew: slew_alpha(sample_rate),
            fade_len,
            fade_pos: fade_len,
            hist: vec![0.0_f32; hist_len * 2],
            hist_len,
            hist_mask: hist_len - 1,
            hist_write: 0,
            delay_ring_l: vec![0.0_f32; delay_len * 2],
            delay_ring_r: vec![0.0_f32; delay_len * 2],
            delay_len,
            delay_mask: delay_len - 1,
            delay_write: 0,
            prev_l,
            prev_r,
            curr_l,
            curr_r,
            cur_delay_l: target_delay_l,
            cur_delay_r: target_delay_r,
            target_delay_l,
            target_delay_r,
            last_angles: None,
            initialized: false,
            tail_remaining: 0,
        }
    }

    /// Configured device sample rate in Hz.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Update the device sample rate, resetting delay and filter state if it changed.
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sanitized = sanitize_sample_rate(sample_rate);
        if self.sample_rate != sanitized {
            self.set_table(KemarTable::for_sample_rate(sanitized));
        }
    }

    pub(crate) fn set_table(&mut self, table: Arc<KemarTable>) {
        if Arc::ptr_eq(&self.table, &table) {
            return;
        }
        let sample_rate = table.sample_rate;
        let taps = table.taps;
        let hist_len = (taps + 4).next_power_of_two();
        let delay_len = (table.max_delay_samples.ceil() as usize + 4)
            .max(4)
            .next_power_of_two();
        self.table = table;
        self.sample_rate = sample_rate;
        self.slew = slew_alpha(sample_rate);
        self.fade_len = fade_len_for_rate(sample_rate);
        self.hist_len = hist_len;
        self.hist_mask = hist_len - 1;
        self.hist.resize(hist_len * 2, 0.0);
        self.delay_len = delay_len;
        self.delay_mask = delay_len - 1;
        self.delay_ring_l.resize(delay_len * 2, 0.0);
        self.delay_ring_r.resize(delay_len * 2, 0.0);
        self.prev_l.resize(taps, 0.0);
        self.prev_r.resize(taps, 0.0);
        self.curr_l.resize(taps, 0.0);
        self.curr_r.resize(taps, 0.0);
        let (dl, dr) = self
            .table
            .lookup_into(0.0, 0.0, &mut self.curr_l, &mut self.curr_r);
        self.prev_l.copy_from_slice(&self.curr_l);
        self.prev_r.copy_from_slice(&self.curr_r);
        self.target_delay_l = dl;
        self.target_delay_r = dr;
        self.cur_delay_l = dl;
        self.cur_delay_r = dr;
        self.reset();
    }

    #[cfg(test)]
    pub(crate) fn table_arc(&self) -> &Arc<KemarTable> {
        &self.table
    }

    /// Clear delay memory, filter state, and active tail so no audio bleeds into the next sound.
    pub fn reset(&mut self) {
        self.hist.fill(0.0);
        self.hist_write = 0;
        self.delay_ring_l.fill(0.0);
        self.delay_ring_r.fill(0.0);
        self.delay_write = 0;
        self.fade_pos = self.fade_len;
        self.last_angles = None;
        self.initialized = false;
        self.tail_remaining = 0;
    }

    /// Set target HRTF parameters from relative `(azimuth, elevation)` in radians.
    pub fn update(&mut self, azimuth: f32, elevation: f32) {
        let (az, el) = if azimuth.is_finite() && elevation.is_finite() {
            (azimuth, elevation)
        } else {
            (0.0, 0.0)
        };
        if let Some((prev_az, prev_el)) = self.last_angles
            && (az - prev_az).abs() < 1e-5
            && (el - prev_el).abs() < 1e-5
        {
            return;
        }
        self.last_angles = Some((az, el));

        if self.initialized {
            if self.fade_pos < self.fade_len {
                let w = self.fade_pos as f32 / self.fade_len as f32;
                for (p, &c) in self.prev_l.iter_mut().zip(&self.curr_l) {
                    *p += (c - *p) * w;
                }
                for (p, &c) in self.prev_r.iter_mut().zip(&self.curr_r) {
                    *p += (c - *p) * w;
                }
            } else {
                self.prev_l.copy_from_slice(&self.curr_l);
                self.prev_r.copy_from_slice(&self.curr_r);
            }
            self.fade_pos = 0;
        }

        let (dl, dr) = self
            .table
            .lookup_into(az, el, &mut self.curr_l, &mut self.curr_r);
        self.target_delay_l = dl;
        self.target_delay_r = dr;
    }

    /// Set target HRTF parameters for a source at `position` heard by `listener`.
    pub fn update_for_listener(&mut self, listener: &Listener3d, position: [f32; 3]) {
        let (azimuth, elevation) = relative_angles(listener, position);
        self.update(azimuth, project_rts_elevation(elevation));
    }

    /// Whether unread contralateral ITD delay or filter tail samples remain after input stops.
    pub fn has_tail(&self) -> bool {
        self.tail_remaining > 0
    }

    /// Process one mono input sample into a binaural `(left, right)` stereo pair.
    pub fn process(&mut self, mono: f32) -> (f32, f32) {
        let out = self.process_inner(mono);
        let max_delay = self
            .cur_delay_l
            .max(self.cur_delay_r)
            .max(self.target_delay_l)
            .max(self.target_delay_r);
        self.tail_remaining = self.table.taps + (max_delay.ceil() as usize) + 2;
        out
    }

    /// Drain one sample of post-input delay/filter tail, returning `None` once drained.
    pub fn process_tail(&mut self) -> Option<(f32, f32)> {
        if self.tail_remaining == 0 {
            return None;
        }
        let out = self.process_inner(0.0);
        self.tail_remaining -= 1;
        if self.tail_remaining == 0 {
            self.reset();
        }
        Some(out)
    }

    #[inline]
    fn process_inner(&mut self, mono: f32) -> (f32, f32) {
        let x = if mono.is_finite() {
            flush_state(mono)
        } else {
            0.0
        };
        if !self.initialized {
            // Snap on the very first active sample so attacks do not chirp from centre.
            self.prev_l.copy_from_slice(&self.curr_l);
            self.prev_r.copy_from_slice(&self.curr_r);
            self.cur_delay_l = self.target_delay_l;
            self.cur_delay_r = self.target_delay_r;
            self.fade_pos = self.fade_len;
            self.initialized = true;
        } else {
            self.cur_delay_l += (self.target_delay_l - self.cur_delay_l) * self.slew;
            self.cur_delay_r += (self.target_delay_r - self.cur_delay_r) * self.slew;
        }

        let hw = self.hist_write;
        self.hist[hw] = x;
        self.hist[hw + self.hist_len] = x;
        let taps = self.table.taps;
        let end = hw + self.hist_len + 1;
        let window = &self.hist[end - taps..end];
        self.hist_write = (hw + 1) & self.hist_mask;

        let (yl, yr) = if self.fade_pos < self.fade_len {
            let w = self.fade_pos as f32 / self.fade_len as f32;
            let yl0 = dot_fir(window, &self.prev_l);
            let yl1 = dot_fir(window, &self.curr_l);
            let yr0 = dot_fir(window, &self.prev_r);
            let yr1 = dot_fir(window, &self.curr_r);
            self.fade_pos += 1;
            (yl0 + (yl1 - yl0) * w, yr0 + (yr1 - yr0) * w)
        } else {
            (dot_fir(window, &self.curr_l), dot_fir(window, &self.curr_r))
        };

        let dw = self.delay_write;
        self.delay_ring_l[dw] = flush_state(yl);
        self.delay_ring_l[dw + self.delay_len] = self.delay_ring_l[dw];
        self.delay_ring_r[dw] = flush_state(yr);
        self.delay_ring_r[dw + self.delay_len] = self.delay_ring_r[dw];

        let out_l =
            read_fractional_doubled(&self.delay_ring_l, dw, self.delay_len, self.cur_delay_l);
        let out_r =
            read_fractional_doubled(&self.delay_ring_r, dw, self.delay_len, self.cur_delay_r);
        self.delay_write = (dw + 1) & self.delay_mask;
        (flush_state(out_l), flush_state(out_r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{PI, TAU};

    fn render_white_noise(sample_rate: u32, az: f32, el: f32, frames: usize) -> Vec<(f32, f32)> {
        let mut hrtf = ChannelHrtf::new(sample_rate);
        hrtf.update(az, el);
        let mut seed = 0x1234_5678_u32;
        (0..frames)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let u = ((seed >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0;
                hrtf.process(u * 0.5)
            })
            .collect()
    }

    fn rms(samples: &[(f32, f32)], right: bool) -> f32 {
        let sum: f32 = samples
            .iter()
            .map(|&(l, r)| {
                let s = if right { r } else { l };
                s * s
            })
            .sum();
        (sum / samples.len() as f32).sqrt()
    }

    fn dft_mag_mono(samples: &[f32], sample_rate: u32, freq_hz: f32) -> f32 {
        let w = TAU * freq_hz / sample_rate as f32;
        let mut re = 0.0f64;
        let mut im = 0.0f64;
        for (n, &x) in samples.iter().enumerate() {
            let phase = f64::from(w) * n as f64;
            re += f64::from(x) * phase.cos();
            im -= f64::from(x) * phase.sin();
        }
        (re.hypot(im) / samples.len() as f64) as f32
    }

    fn impulse_response(sample_rate: u32, az: f32, el: f32, len: usize) -> (Vec<f32>, Vec<f32>) {
        let mut hrtf = ChannelHrtf::new(sample_rate);
        hrtf.update(az, el);
        let mut left = Vec::with_capacity(len);
        let mut right = Vec::with_capacity(len);
        for i in 0..len {
            let x = if i == 16 { 1.0 } else { 0.0 };
            let (l, r) = hrtf.process(x);
            left.push(l);
            right.push(r);
        }
        (left, right)
    }

    fn lowpass_2k_lag_ms(left: &[f32], right: &[f32], sample_rate: u32) -> f32 {
        // Second-order zero-phase-matched lowpass (~1.8 kHz) isolates duplex-theory ITD.
        let rc = 1.0 / (TAU * 1_800.0);
        let dt = 1.0 / sample_rate as f32;
        let alpha = dt / (rc + dt);
        let filter = |sig: &[f32]| -> Vec<f32> {
            let mut y = vec![0.0_f32; sig.len()];
            let mut prev = 0.0_f32;
            for (i, &x) in sig.iter().enumerate() {
                prev += alpha * (x - prev);
                y[i] = prev;
            }
            y
        };
        let fl = filter(left);
        let fr = filter(right);
        let max_lag = ((0.0012 * sample_rate as f32).ceil() as isize).max(16);
        let mut best_lag = 0_isize;
        let mut best_corr = f32::NEG_INFINITY;
        for lag in -max_lag..=max_lag {
            let mut corr = 0.0_f32;
            for i in 0..fl.len() as isize {
                let j = i + lag;
                if (0..fr.len() as isize).contains(&j) {
                    corr += fl[i as usize] * fr[j as usize];
                }
            }
            if corr > best_corr {
                best_corr = corr;
                best_lag = lag;
            }
        }
        best_lag as f32 * 1000.0 / sample_rate as f32
    }

    #[test]
    fn kemar_binary_table_integrity_and_front_center_loudness() {
        let raw = KemarRaw::get();
        assert_eq!(raw.sample_rate, 44_100);
        assert_eq!(raw.taps, 96);
        assert_eq!(raw.rings.len(), 14);
        assert_eq!(raw.itd_samples.len(), 368);
        assert!(KEMAR_COMPACT_BIN.len() <= 200 * 1024);

        let table_44k = KemarTable::for_sample_rate(44_100);
        let mut l = vec![0.0; table_44k.taps()];
        let mut r = vec![0.0; table_44k.taps()];
        let (dl, dr) = table_44k.lookup_into(0.0, 0.0, &mut l, &mut r);
        assert_eq!(dl, 0.0);
        assert_eq!(dr, 0.0);
        assert_eq!(l, r);
        let l2: f32 = l.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((l2 - 1.0).abs() < 0.01, "front center L2 norm = {l2}");

        // Front-center broadband RMS matches unity_centre loudness at 44.1 kHz, and in-band
        // game-SFX harmonic chord RMS stays consistent across all device sample rates.
        let white_44k = render_white_noise(44_100, 0.0, 0.0, 8192);
        let white_in_rms = {
            let mut seed = 0x1234_5678_u32;
            let sum: f32 = (0..8192)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let u = ((seed >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0;
                    (u * 0.5) * (u * 0.5)
                })
                .sum();
            (sum / 8192.0).sqrt()
        };
        let white_out_rms = rms(&white_44k[512..], false);
        assert!(
            (white_out_rms - white_in_rms).abs() / white_in_rms < 0.03,
            "44.1 kHz front center white-noise RMS {white_out_rms} vs input {white_in_rms}"
        );

        for &rate in &[22_050_u32, 44_100, 48_000, 96_000] {
            let mut hrtf = ChannelHrtf::new(rate);
            hrtf.update(0.0, 0.0);
            let frames = (rate as usize) / 4;
            let mut in_sq = 0.0_f32;
            let mut rendered = Vec::with_capacity(frames);
            for i in 0..frames {
                let t = i as f32 / rate as f32;
                let x = 0.15
                    * ((TAU * 250.0 * t).sin()
                        + (TAU * 500.0 * t).sin()
                        + (TAU * 1_000.0 * t).sin()
                        + (TAU * 2_000.0 * t).sin()
                        + (TAU * 4_000.0 * t).sin());
                if i >= 512 {
                    in_sq += x * x;
                }
                rendered.push(hrtf.process(x));
            }
            let in_rms = (in_sq / (frames - 512) as f32).sqrt();
            let out_rms = rms(&rendered[512..], false);
            assert!(
                (out_rms - in_rms).abs() / in_rms < 0.10,
                "rate {rate}: front center SFX chord RMS {out_rms} vs input {in_rms}"
            );
        }
    }

    #[test]
    fn left_and_right_sources_produce_strong_measured_ild_and_itd_across_rates() {
        for &rate in &[22_050_u32, 44_100, 48_000, 96_000] {
            let (left, right) = impulse_response(rate, FRAC_PI_2, 0.0, 1024);
            let itd_ms = lowpass_2k_lag_ms(&left, &right, rate);
            assert!(
                (0.60..=0.80).contains(&itd_ms),
                "rate {rate}: expected 90-deg ITD ~0.71 ms, got {itd_ms} ms"
            );

            // Broadband ILD > 6 dB (measured KEMAR is ~9.5 dB at 22kHz and ~14.5 dB at 44k-96kHz).
            let left_noise = render_white_noise(rate, FRAC_PI_2, 0.0, 8192);
            let rms_l = rms(&left_noise[512..], false);
            let rms_r = rms(&left_noise[512..], true);
            let ild_db = 20.0 * (rms_l / rms_r).log10();
            assert!(
                ild_db > 6.0,
                "rate {rate}: expected strong lateral ILD > 6 dB, got {ild_db:.2} dB"
            );

            // Mirror symmetry for hard right (-pi/2).
            let right_noise = render_white_noise(rate, -FRAC_PI_2, 0.0, 8192);
            let r_ild_db =
                20.0 * (rms(&right_noise[512..], true) / rms(&right_noise[512..], false)).log10();
            assert!(
                (r_ild_db - ild_db).abs() < 0.1,
                "rate {rate}: asymmetric mirror ILD {ild_db} vs {r_ild_db}"
            );
        }
    }

    #[test]
    fn median_plane_is_symmetric_and_differentiates_front_back_and_elevation() {
        // Test all median poles plus odd-count elevation 50 deg crossing 180 deg.
        for &(az, el) in &[
            (0.0_f32, 0.0_f32),
            (PI, 0.0),
            (PI, 50.0_f32.to_radians()),
            (0.0, FRAC_PI_2),
            (0.0, -FRAC_PI_2),
            (FRAC_PI_2, FRAC_PI_2),
        ] {
            let samples = render_white_noise(48_000, az, el, 1024);
            for (i, &(l, r)) in samples.iter().enumerate() {
                assert!(
                    (l - r).abs() < 1e-6,
                    "median plane asymmetry at ({az}, {el}) sample {i}: {l} vs {r}"
                );
            }
        }

        // Front (0 deg) vs rear (180 deg) inside Myth's 22 kHz SFX bandwidth (200 Hz..9 kHz):
        // front has strong 4 kHz presence and deeper 8 kHz concha notch; rear has 9 kHz notch.
        let front_noise = render_white_noise(48_000, 0.0, 0.0, 16_384);
        let rear_noise = render_white_noise(48_000, PI, 0.0, 16_384);
        let front_l: Vec<f32> = front_noise.iter().map(|s| s.0).collect();
        let rear_l: Vec<f32> = rear_noise.iter().map(|s| s.0).collect();

        let front_4k = dft_mag_mono(&front_l[512..], 48_000, 4_000.0);
        let rear_4k = dft_mag_mono(&rear_l[512..], 48_000, 4_000.0);
        let front_8k = dft_mag_mono(&front_l[512..], 48_000, 8_000.0);
        let rear_8k = dft_mag_mono(&rear_l[512..], 48_000, 8_000.0);
        assert!(
            front_4k > rear_4k * 1.4 && rear_8k > front_8k * 1.6,
            "expected front/back KEMAR spectral differentiation: 4k ({front_4k} vs {rear_4k}), 8k ({front_8k} vs {rear_8k})"
        );

        // Elevation cues inside 22 kHz SFX bandwidth: low (-40 deg) has deep 6-7 kHz pinna notch
        // compared to high (+60 deg).
        let low_noise = render_white_noise(48_000, 0.0, -40.0_f32.to_radians(), 16_384);
        let high_noise = render_white_noise(48_000, 0.0, 60.0_f32.to_radians(), 16_384);
        let low_l: Vec<f32> = low_noise.iter().map(|s| s.0).collect();
        let high_l: Vec<f32> = high_noise.iter().map(|s| s.0).collect();

        let low_7k = dft_mag_mono(&low_l[512..], 48_000, 7_000.0);
        let high_7k = dft_mag_mono(&high_l[512..], 48_000, 7_000.0);
        let low_6k = dft_mag_mono(&low_l[512..], 48_000, 6_000.0);
        let high_6k = dft_mag_mono(&high_l[512..], 48_000, 6_000.0);
        assert!(
            high_7k > low_7k * 2.0 && high_6k > low_6k * 1.8,
            "expected KEMAR elevation cues: 6k ({low_6k} vs {high_6k}), 7k ({low_7k} vs {high_7k})"
        );
    }

    #[test]
    fn rts_elevation_projection_preserves_overhead_lateral_cues() {
        // Listener high overhead looking across ground battle at ~-55 deg below horizon, 90 deg left.
        let listener = Listener3d {
            position: [0.0, 0.0, 14.3],
            facing: 0.0,
            velocity: [0.0; 3],
        };
        let target = [0.0, 10.0, 0.0];
        let (_, raw_el) = relative_angles(&listener, target);
        assert!(raw_el < -50.0_f32.to_radians());
        let projected = project_rts_elevation(raw_el);
        assert!(projected > -30.0_f32.to_radians() && projected < -20.0_f32.to_radians());

        let mut hrtf = ChannelHrtf::new(48_000);
        hrtf.update_for_listener(&listener, target);
        let mut seed = 0xCAFE_BABE_u32;
        let out: Vec<(f32, f32)> = (0..8192)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let u = ((seed >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0;
                hrtf.process(u * 0.5)
            })
            .collect();
        let ild_db = 20.0 * (rms(&out[512..], false) / rms(&out[512..], true)).log10();
        assert!(
            ild_db > 10.0,
            "expected strong lateral ILD under overhead RTS camera, got {ild_db:.2} dB"
        );
    }

    #[test]
    fn rapid_360_azimuth_sweep_is_finite_bounded_and_click_free() {
        for &rate in &[22_050_u32, 44_100, 48_000, 96_000] {
            let mut hrtf = ChannelHrtf::new(rate);
            let total = (rate as usize) / 2;
            let block = 64;
            let mut prev = (0.0_f32, 0.0_f32);
            let mut max_delta = 0.0_f32;
            let mut max_abs = 0.0_f32;
            let tone_step = TAU * 300.0 / rate as f32;
            for i in 0..total {
                if i % block == 0 {
                    let az = (i as f32 / total as f32) * TAU * 2.0;
                    let el = ((i as f32 / total as f32) * TAU).sin() * 0.7;
                    hrtf.update(az, el);
                }
                let x = (i as f32 * tone_step).sin() * 0.5;
                let (l, r) = hrtf.process(x);
                assert!(l.is_finite() && r.is_finite(), "non-finite at rate {rate}");
                max_abs = max_abs.max(l.abs()).max(r.abs());
                if i > 0 {
                    max_delta = max_delta.max((l - prev.0).abs()).max((r - prev.1).abs());
                }
                prev = (l, r);
            }
            assert!(
                max_abs <= 1.0,
                "rate {rate}: sample exceeded bound ({max_abs})"
            );
            assert!(
                max_delta < 0.09,
                "rate {rate}: click detected during sweep (max delta {max_delta})"
            );
        }
    }

    #[test]
    fn non_finite_inputs_do_not_poison_channel_hrtf() {
        let mut hrtf = ChannelHrtf::new(48_000);
        hrtf.update(f32::NAN, f32::INFINITY);
        let (l, r) = hrtf.process(f32::NAN);
        assert!(l.is_finite() && r.is_finite());
        let (l2, r2) = hrtf.process(0.25);
        assert!(l2.is_finite() && r2.is_finite());
    }
}
