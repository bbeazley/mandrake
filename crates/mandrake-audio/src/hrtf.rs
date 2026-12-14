//! Pure-Rust sample-rate-adaptive binaural HRTF spatializer.
//!
//! Synthesizes directional headphone cues from relative `(azimuth, elevation)`:
//! - **ITD:** Woodworth-Schlosberg spherical-head delay on the contralateral ear with linear
//!   fractional interpolation and per-sample exponential slew.
//! - **Head shadowing & ILD:** Brown-Duda first-order spherical diffraction shelf parameterized by
//!   ear incidence angle, matching classic centred mono loudness on the median plane.
//! - **Pinna cues:** Two-stage biquad filter per ear providing front/back presence vs. rear
//!   shadowing and an elevation-dependent pinna notch.

use std::f32::consts::{FRAC_PI_2, TAU};

use crate::device3d::{Listener3d, SPEED_OF_SOUND, relative_angles};

/// Average adult human head radius in metres used by Woodworth-Schlosberg and Brown-Duda.
pub const HEAD_RADIUS_M: f32 = 0.0875;

const DEFAULT_SAMPLE_RATE: u32 = 48_000;
const MIN_SAMPLE_RATE: u32 = 8_000;
const MAX_SAMPLE_RATE: u32 = 384_000;
const RING_LEN: usize = 512;
const RING_MASK: usize = RING_LEN - 1;
const SLEW_TAU_SECS: f32 = 0.012;
const TAIL_FILTER_SAMPLES: usize = 64;
const ANTI_DENORMAL: f32 = 1e-18;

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
fn flush_state(v: f32) -> f32 {
    if !v.is_finite() || v.abs() < ANTI_DENORMAL {
        0.0
    } else {
        v
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct HeadCoeffs {
    b0: f32,
    b1: f32,
    a1: f32,
}

impl Default for HeadCoeffs {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            a1: 0.0,
        }
    }
}

impl HeadCoeffs {
    fn for_ear(sample_rate: f32, cos_ear: f32) -> Self {
        let mu = cos_ear.clamp(-1.0, 1.0);
        // Smoothly maps contralateral (-1) -> 0.20, median (0) -> 1.00, ipsilateral (+1) -> 1.50
        // so the median plane stays spectrally flat while keeping C-infinity continuity.
        let alpha = 1.0 + 0.65 * mu - 0.15 * mu * mu;
        let g_ild = 1.0 + 0.18 * mu - 0.06 * mu * mu;
        let wc = 2.0 * SPEED_OF_SOUND / HEAD_RADIUS_M;
        let k = (wc / (2.0 * sample_rate)).min(1.3).tan();
        let inv = 1.0 / (k + 1.0);
        Self {
            b0: g_ild * (k + alpha) * inv,
            b1: g_ild * (k - alpha) * inv,
            a1: (k - 1.0) * inv,
        }
    }

    #[inline]
    fn lerp_in_place(&mut self, target: &Self, t: f32) {
        self.b0 += (target.b0 - self.b0) * t;
        self.b1 += (target.b1 - self.b1) * t;
        self.a1 += (target.a1 - self.a1) * t;
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct HeadFilterState {
    x1: f32,
    y1: f32,
}

impl HeadFilterState {
    #[inline]
    fn process(&mut self, x: f32, c: &HeadCoeffs) -> f32 {
        let y = flush_state(c.b0 * x + c.b1 * self.x1 - c.a1 * self.y1);
        self.x1 = x;
        self.y1 = y;
        y
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct BiquadCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }
}

impl BiquadCoeffs {
    fn peaking(sample_rate: f32, freq_hz: f32, q: f32, gain_db: f32) -> Self {
        if !gain_db.is_finite() || gain_db.abs() < 1e-4 {
            return Self::default();
        }
        let f0 = freq_hz.clamp(50.0, 0.45 * sample_rate);
        let w0 = TAU * f0 / sample_rate;
        let alpha = w0.sin() / (2.0 * q.max(0.1));
        let cos_w0 = w0.cos();
        let amp = 10.0_f32.powf(gain_db / 40.0);
        let inv_a0 = 1.0 / (1.0 + alpha / amp);
        let a1 = (-2.0 * cos_w0) * inv_a0;
        Self {
            b0: (1.0 + alpha * amp) * inv_a0,
            b1: a1,
            b2: (1.0 - alpha * amp) * inv_a0,
            a1,
            a2: (1.0 - alpha / amp) * inv_a0,
        }
    }

    #[inline]
    fn lerp_in_place(&mut self, target: &Self, t: f32) {
        self.b0 += (target.b0 - self.b0) * t;
        self.b1 += (target.b1 - self.b1) * t;
        self.b2 += (target.b2 - self.b2) * t;
        self.a1 += (target.a1 - self.a1) * t;
        self.a2 += (target.a2 - self.a2) * t;
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct BiquadState {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl BiquadState {
    #[inline]
    fn process(&mut self, x: f32, c: &BiquadCoeffs) -> f32 {
        let y = flush_state(
            c.b0 * x + c.b1 * self.x1 + c.b2 * self.x2 - c.a1 * self.y1 - c.a2 * self.y2,
        );
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct HrtfParams {
    delay_l: f32,
    delay_r: f32,
    head_l: HeadCoeffs,
    head_r: HeadCoeffs,
    pinna_a: BiquadCoeffs,
    pinna_b: BiquadCoeffs,
}

impl HrtfParams {
    fn from_angles(sample_rate: u32, azimuth: f32, elevation: f32) -> Self {
        let sr = sample_rate as f32;
        let (az, el) = if azimuth.is_finite() && elevation.is_finite() {
            (azimuth, elevation.clamp(-FRAC_PI_2, FRAC_PI_2))
        } else {
            (0.0, 0.0)
        };
        let mut cos_el = el.cos().max(0.0);
        if cos_el < 1e-5 {
            cos_el = 0.0;
        }
        let mut sin_theta = (az.sin() * cos_el).clamp(-1.0, 1.0);
        if sin_theta.abs() < 1e-5 {
            sin_theta = 0.0;
        }
        let theta = sin_theta.asin();
        let abs_theta = theta.abs();

        let itd_sec = (HEAD_RADIUS_M / SPEED_OF_SOUND) * (abs_theta + abs_theta.sin());
        let itd_samples = (itd_sec * sr).clamp(0.0, (RING_LEN - 2) as f32);
        let (delay_l, delay_r) = if theta >= 0.0 {
            (0.0, itd_samples)
        } else {
            (itd_samples, 0.0)
        };

        let head_l = HeadCoeffs::for_ear(sr, sin_theta);
        let head_r = HeadCoeffs::for_ear(sr, -sin_theta);

        let front_ness = (az.cos() * cos_el).clamp(-1.0, 1.0);
        let el_norm = (el / FRAC_PI_2).clamp(-1.0, 1.0);
        let pinna_scale = ((sr - 8_000.0) / 8_000.0).clamp(0.0, 1.0);

        let freq_a = 4_000.0_f32.min(0.42 * sr);
        let db_a = 2.5 * front_ness * pinna_scale;
        let pinna_a = BiquadCoeffs::peaking(sr, freq_a, 0.9, db_a);

        let rear = (-front_ness).max(0.0);
        let freq_b = (8_500.0 + 2_000.0 * el_norm - 1_000.0 * rear).clamp(5_000.0, 0.45 * sr);
        let q_b = 2.4 - 0.6 * rear;
        let db_b = (-5.5 + 2.5 * front_ness) * pinna_scale;
        let pinna_b = BiquadCoeffs::peaking(sr, freq_b, q_b, db_b);

        Self {
            delay_l,
            delay_r,
            head_l,
            head_r,
            pinna_a,
            pinna_b,
        }
    }

    #[inline]
    fn lerp_in_place(&mut self, target: &Self, t: f32) {
        self.delay_l += (target.delay_l - self.delay_l) * t;
        self.delay_r += (target.delay_r - self.delay_r) * t;
        self.head_l.lerp_in_place(&target.head_l, t);
        self.head_r.lerp_in_place(&target.head_r, t);
        self.pinna_a.lerp_in_place(&target.pinna_a, t);
        self.pinna_b.lerp_in_place(&target.pinna_b, t);
    }
}

#[inline]
fn read_fractional(ring: &[f32; RING_LEN], write_idx: usize, delay: f32) -> f32 {
    let clamped = delay.clamp(0.0, (RING_LEN - 2) as f32);
    let int_delay = clamped.floor() as usize;
    let frac = clamped - int_delay as f32;
    let i0 = write_idx.wrapping_sub(int_delay) & RING_MASK;
    let i1 = write_idx.wrapping_sub(int_delay + 1) & RING_MASK;
    let s0 = ring[i0];
    let s1 = ring[i1];
    s0 + (s1 - s0) * frac
}

/// Per-channel binaural HRTF filter and fractional-delay ITD state.
#[derive(Debug, Clone)]
pub struct ChannelHrtf {
    sample_rate: u32,
    slew: f32,
    ring: [f32; RING_LEN],
    write_idx: usize,
    head_l: HeadFilterState,
    head_r: HeadFilterState,
    pinna_a_l: BiquadState,
    pinna_a_r: BiquadState,
    pinna_b_l: BiquadState,
    pinna_b_r: BiquadState,
    current: HrtfParams,
    target: HrtfParams,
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
        let sample_rate = sanitize_sample_rate(sample_rate);
        let default_params = HrtfParams::from_angles(sample_rate, 0.0, 0.0);
        Self {
            sample_rate,
            slew: slew_alpha(sample_rate),
            ring: [0.0; RING_LEN],
            write_idx: 0,
            head_l: HeadFilterState::default(),
            head_r: HeadFilterState::default(),
            pinna_a_l: BiquadState::default(),
            pinna_a_r: BiquadState::default(),
            pinna_b_l: BiquadState::default(),
            pinna_b_r: BiquadState::default(),
            current: default_params,
            target: default_params,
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
            self.sample_rate = sanitized;
            self.slew = slew_alpha(sanitized);
            self.reset();
        }
    }

    /// Clear delay memory, filter state, and active tail so no audio bleeds into the next sound.
    pub fn reset(&mut self) {
        self.ring.fill(0.0);
        self.write_idx = 0;
        self.head_l = HeadFilterState::default();
        self.head_r = HeadFilterState::default();
        self.pinna_a_l = BiquadState::default();
        self.pinna_a_r = BiquadState::default();
        self.pinna_b_l = BiquadState::default();
        self.pinna_b_r = BiquadState::default();
        self.initialized = false;
        self.tail_remaining = 0;
    }

    /// Set target HRTF parameters from relative `(azimuth, elevation)` in radians.
    pub fn update(&mut self, azimuth: f32, elevation: f32) {
        self.target = HrtfParams::from_angles(self.sample_rate, azimuth, elevation);
    }

    /// Set target HRTF parameters for a source at `position` heard by `listener`.
    pub fn update_for_listener(&mut self, listener: &Listener3d, position: [f32; 3]) {
        let (azimuth, elevation) = relative_angles(listener, position);
        self.update(azimuth, elevation);
    }

    /// Whether unread contralateral ITD delay or filter tail samples remain after input stops.
    pub fn has_tail(&self) -> bool {
        self.tail_remaining > 0
    }

    /// Process one mono input sample into a binaural `(left, right)` stereo pair.
    pub fn process(&mut self, mono: f32) -> (f32, f32) {
        let out = self.process_inner(mono);
        let max_delay = self.current.delay_l.max(self.current.delay_r);
        self.tail_remaining = (max_delay.ceil() as usize) + TAIL_FILTER_SAMPLES;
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
        let x = if mono.is_finite() { mono } else { 0.0 };
        if !self.initialized {
            // Snap on the very first active sample so attacks do not chirp from centre.
            self.current = self.target;
            self.initialized = true;
        } else {
            self.current.lerp_in_place(&self.target, self.slew);
        }

        self.ring[self.write_idx] = x;
        let dl = read_fractional(&self.ring, self.write_idx, self.current.delay_l);
        let dr = read_fractional(&self.ring, self.write_idx, self.current.delay_r);
        self.write_idx = (self.write_idx + 1) & RING_MASK;

        let hl = self.head_l.process(dl, &self.current.head_l);
        let hr = self.head_r.process(dr, &self.current.head_r);

        let al = self.pinna_a_l.process(hl, &self.current.pinna_a);
        let ar = self.pinna_a_r.process(hr, &self.current.pinna_a);

        let l = self.pinna_b_l.process(al, &self.current.pinna_b);
        let r = self.pinna_b_r.process(ar, &self.current.pinna_b);
        (l, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn render_tone(
        sample_rate: u32,
        az: f32,
        el: f32,
        freq: f32,
        frames: usize,
    ) -> Vec<(f32, f32)> {
        let mut hrtf = ChannelHrtf::new(sample_rate);
        hrtf.update(az, el);
        (0..frames)
            .map(|i| {
                let s = (TAU * freq * i as f32 / sample_rate as f32).sin();
                hrtf.process(s)
            })
            .collect()
    }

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

    #[test]
    fn left_and_right_sources_produce_contralateral_itd_and_ipsilateral_ild() {
        for &rate in &[22_050_u32, 44_100, 48_000, 96_000] {
            // Broadband pulse train/impulse so cross-correlation peaks cleanly at exact ITD lag.
            let mut hrtf = ChannelHrtf::new(rate);
            hrtf.update(FRAC_PI_2, 0.0); // hard left (+pi/2)
            let len = 512;
            let mut left = Vec::with_capacity(len);
            let mut right = Vec::with_capacity(len);
            for i in 0..len {
                let x = if i == 16 { 1.0 } else { 0.0 };
                let (l, r) = hrtf.process(x);
                left.push(l);
                right.push(r);
            }
            let expected_lag = ((HEAD_RADIUS_M / SPEED_OF_SOUND) * (FRAC_PI_2 + 1.0) * rate as f32)
                .round() as isize;
            let mut best_lag = 0isize;
            let mut best_corr = f32::NEG_INFINITY;
            for lag in -128..=128_isize {
                let mut corr = 0.0f32;
                for i in 0..len as isize {
                    let j = i + lag;
                    if (0..len as isize).contains(&j) {
                        corr += left[i as usize] * right[j as usize];
                    }
                }
                if corr > best_corr {
                    best_corr = corr;
                    best_lag = lag;
                }
            }
            assert!(
                (best_lag - expected_lag).abs() <= 1,
                "rate {rate}: expected right-ear ITD lag ~{expected_lag}, got {best_lag}"
            );

            // Broadband white noise: ipsilateral ear has higher RMS and far higher HF energy.
            let left_noise = render_white_noise(rate, FRAC_PI_2, 0.0, 4096);
            let rms_l = rms(&left_noise, false);
            let rms_r = rms(&left_noise, true);
            assert!(
                rms_l > rms_r * 1.4,
                "rate {rate}: expected left RMS > right RMS for left source ({rms_l} vs {rms_r})"
            );

            let hf_left = render_tone(rate, FRAC_PI_2, 0.0, 5_000.0, 2048);
            let hf_l = rms(&hf_left[256..], false);
            let hf_r = rms(&hf_left[256..], true);
            assert!(
                hf_l > hf_r * 3.0,
                "rate {rate}: expected strong HF head shadow ({hf_l} vs {hf_r})"
            );

            // Mirror symmetry for hard right (-pi/2).
            let right_noise = render_white_noise(rate, -FRAC_PI_2, 0.0, 4096);
            assert!(rms(&right_noise, true) > rms(&right_noise, false) * 1.4);
        }
    }

    #[test]
    fn median_plane_is_symmetric_and_differentiates_front_back_and_elevation() {
        for &(az, el) in &[
            (0.0_f32, 0.0_f32),
            (PI, 0.0),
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

        // Front (0 deg) vs rear (180 deg): 4 kHz presence and 7.5 kHz rear shadow differ strongly.
        let front_4k = render_tone(48_000, 0.0, 0.0, 4_000.0, 2048);
        let rear_4k = render_tone(48_000, PI, 0.0, 4_000.0, 2048);
        assert!(
            rms(&front_4k[512..], false) > rms(&rear_4k[512..], false) * 1.4,
            "expected brighter 4 kHz in front than rear"
        );

        let front_7k5 = render_tone(48_000, 0.0, 0.0, 7_500.0, 2048);
        let rear_7k5 = render_tone(48_000, PI, 0.0, 7_500.0, 2048);
        assert!(
            rms(&front_7k5[512..], false) > rms(&rear_7k5[512..], false) * 1.6,
            "expected deeper 7.5 kHz shadow behind listener"
        );

        // Elevation cue: low elevation notches around ~6.8 kHz; high elevation notches around ~10.2 kHz.
        let low_noise = render_white_noise(48_000, 0.0, -FRAC_PI_2 * 0.85, 8192);
        let high_noise = render_white_noise(48_000, 0.0, FRAC_PI_2 * 0.85, 8192);
        let low_l: Vec<f32> = low_noise.iter().map(|s| s.0).collect();
        let high_l: Vec<f32> = high_noise.iter().map(|s| s.0).collect();

        // Low source is notched at 6.8 kHz while high source is not; high source is notched at 10.2 kHz.
        let low_6k8 = dft_mag_mono(&low_l[512..], 48_000, 6_800.0);
        let high_6k8 = dft_mag_mono(&high_l[512..], 48_000, 6_800.0);
        let low_10k2 = dft_mag_mono(&low_l[512..], 48_000, 10_200.0);
        let high_10k2 = dft_mag_mono(&high_l[512..], 48_000, 10_200.0);
        assert!(
            high_6k8 > low_6k8 * 1.3 && low_10k2 > high_10k2 * 1.3,
            "expected elevation pinna notch shift: 6.8k (low={low_6k8}, high={high_6k8}), 10.2k (low={low_10k2}, high={high_10k2})"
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
            // Smooth 300 Hz sine wave with rapid 360-degree sweep across 0.5 s.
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
