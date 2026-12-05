use std::f64::consts::PI;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowSequence {
    OnlyLong = 0,
    LongStart = 1,
    EightShort = 2,
    LongStop = 3,
}

impl WindowSequence {
    pub fn from_bits(bits: u32) -> Self {
        match bits & 3 {
            0 => Self::OnlyLong,
            1 => Self::LongStart,
            2 => Self::EightShort,
            _ => Self::LongStop,
        }
    }

    #[inline]
    pub fn is_short(self) -> bool {
        self == Self::EightShort
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowShape {
    #[default]
    Sine = 0,
    Kbd = 1,
}

impl WindowShape {
    pub fn from_bit(bit: bool) -> Self {
        if bit { Self::Kbd } else { Self::Sine }
    }
}

struct ImdctPlan<const L: usize> {
    twiddle_cos: [f32; L],
    twiddle_sin: [f32; L],
    fft_cos: Vec<f32>,
    fft_sin: Vec<f32>,
    bit_rev: [u16; L],
}

impl<const L: usize> ImdctPlan<L> {
    fn new() -> Self {
        let n = (L * 4) as f64;
        let mut twiddle_cos = [0.0f32; L];
        let mut twiddle_sin = [0.0f32; L];
        for m in 0..L {
            let angle = 2.0 * PI * (m as f64 + 0.125) / n;
            twiddle_cos[m] = angle.cos() as f32;
            twiddle_sin[m] = angle.sin() as f32;
        }

        let log2_l = L.trailing_zeros();
        let mut bit_rev = [0u16; L];
        for (i, slot) in bit_rev.iter_mut().enumerate() {
            *slot = (i.reverse_bits() >> (usize::BITS - log2_l)) as u16;
        }

        let mut fft_cos = Vec::with_capacity(L);
        let mut fft_sin = Vec::with_capacity(L);
        let mut half = 1usize;
        while half < L {
            let step = PI / (half as f64);
            for k in 0..half {
                let angle = -step * (k as f64);
                fft_cos.push(angle.cos() as f32);
                fft_sin.push(angle.sin() as f32);
            }
            half <<= 1;
        }

        Self {
            twiddle_cos,
            twiddle_sin,
            fft_cos,
            fft_sin,
            bit_rev,
        }
    }

    fn execute(&self, spec: &[f32], out: &mut [f32]) {
        debug_assert_eq!(spec.len(), L * 2);
        debug_assert_eq!(out.len(), L * 4);

        let mut re = [0.0f32; L];
        let mut im = [0.0f32; L];

        for m in 0..L {
            let xr = spec[2 * m];
            let xi = spec[2 * L - 1 - 2 * m];
            let c = self.twiddle_cos[m];
            let s = self.twiddle_sin[m];
            let rev = self.bit_rev[m] as usize;
            re[rev] = xr * c + xi * s;
            im[rev] = xi * c - xr * s;
        }

        let mut half = 1usize;
        let mut tw_base = 0usize;
        while half < L {
            let step = half << 1;
            let mut group = 0usize;
            while group < L {
                for k in 0..half {
                    let i0 = group + k;
                    let i1 = i0 + half;
                    let wr = self.fft_cos[tw_base + k];
                    let wi = self.fft_sin[tw_base + k];
                    let tr = re[i1] * wr - im[i1] * wi;
                    let ti = re[i1] * wi + im[i1] * wr;
                    re[i1] = re[i0] - tr;
                    im[i1] = im[i0] - ti;
                    re[i0] += tr;
                    im[i0] += ti;
                }
                group += step;
            }
            tw_base += half;
            half = step;
        }

        let scale = 2.0 / ((L * 4) as f32);
        let h = L / 2;

        for p in 0..h {
            let c = self.twiddle_cos[p];
            let s = self.twiddle_sin[p];
            let yr = (re[p] * c + im[p] * s) * scale;
            let yi = (im[p] * c - re[p] * s) * scale;

            out[3 * L + 2 * p] = -yr;
            out[3 * L - 1 - 2 * p] = -yr;
            out[L - 1 - 2 * p] = -yi;
            out[L + 2 * p] = yi;
        }

        for q in 0..h {
            let p = h + q;
            let c = self.twiddle_cos[p];
            let s = self.twiddle_sin[p];
            let yr = (re[p] * c + im[p] * s) * scale;
            let yi = (im[p] * c - re[p] * s) * scale;

            out[2 * q] = yr;
            out[2 * L - 1 - 2 * q] = -yr;
            out[4 * L - 1 - 2 * q] = yi;
            out[2 * L + 2 * q] = yi;
        }
    }
}

fn bessel_i0(x: f64) -> f64 {
    let half_x = 0.5 * x;
    let half_x_sq = half_x * half_x;
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    for k in 1..=60 {
        let kf = k as f64;
        term *= half_x_sq / (kf * kf);
        sum += term;
        if term < sum * 1e-16 {
            break;
        }
    }
    sum
}

fn build_sine_window<const N: usize>() -> [f32; N] {
    let mut w = [0.0f32; N];
    let scale = PI / (N as f64);
    for (i, slot) in w.iter_mut().enumerate() {
        *slot = (scale * (i as f64 + 0.5)).sin() as f32;
    }
    w
}

fn build_kbd_window<const N: usize>(alpha: f64) -> [f32; N] {
    let half = N / 2;
    let pi_alpha = PI * alpha;
    let denom_i0 = bessel_i0(pi_alpha);

    let mut prefix = vec![0.0f64; half + 1];
    let mut running = 0.0f64;
    for (n, slot) in prefix.iter_mut().enumerate() {
        let ratio = (2.0 * n as f64) / (half as f64) - 1.0;
        let arg = (1.0 - ratio * ratio).max(0.0).sqrt();
        let val = bessel_i0(pi_alpha * arg) / denom_i0;
        running += val;
        *slot = running;
    }

    let total = prefix[half];
    let mut w = [0.0f32; N];
    for i in 0..half {
        let val = (prefix[i] / total).sqrt() as f32;
        w[i] = val;
        w[N - 1 - i] = val;
    }
    w
}

struct FilterbankTables {
    long_windows: [[f32; 2048]; 2],
    short_windows: [[f32; 256]; 2],
    imdct_long: ImdctPlan<512>,
    imdct_short: ImdctPlan<64>,
}

fn tables() -> &'static FilterbankTables {
    static TABLES: OnceLock<FilterbankTables> = OnceLock::new();
    TABLES.get_or_init(|| FilterbankTables {
        long_windows: [build_sine_window::<2048>(), build_kbd_window::<2048>(4.0)],
        short_windows: [build_sine_window::<256>(), build_kbd_window::<256>(6.0)],
        imdct_long: ImdctPlan::<512>::new(),
        imdct_short: ImdctPlan::<64>::new(),
    })
}

pub struct ChannelFilterbank {
    overlap: [f32; 1024],
    prev_shape: WindowShape,
    time_buf: [f32; 2048],
    short_buf: [f32; 256],
}

impl Default for ChannelFilterbank {
    fn default() -> Self {
        Self::new()
    }
}

impl ChannelFilterbank {
    pub fn new() -> Self {
        Self {
            overlap: [0.0; 1024],
            prev_shape: WindowShape::Sine,
            time_buf: [0.0; 2048],
            short_buf: [0.0; 256],
        }
    }

    pub fn synthesize(
        &mut self,
        spec: &[f32; 1024],
        seq: WindowSequence,
        cur_shape: WindowShape,
        out: &mut [f32; 1024],
    ) {
        let tbl = tables();
        let prev_idx = self.prev_shape as usize;
        let cur_idx = cur_shape as usize;
        let long_prev = &tbl.long_windows[prev_idx];
        let long_cur = &tbl.long_windows[cur_idx];
        let short_prev = &tbl.short_windows[prev_idx];
        let short_cur = &tbl.short_windows[cur_idx];

        match seq {
            WindowSequence::OnlyLong => {
                tbl.imdct_long.execute(spec, &mut self.time_buf);
                for i in 0..1024 {
                    out[i] = self.overlap[i] + self.time_buf[i] * long_prev[i];
                    self.overlap[i] = self.time_buf[1024 + i] * long_cur[1024 + i];
                }
            }
            WindowSequence::LongStart => {
                tbl.imdct_long.execute(spec, &mut self.time_buf);
                for i in 0..1024 {
                    out[i] = self.overlap[i] + self.time_buf[i] * long_prev[i];
                }
                self.overlap[..448].copy_from_slice(&self.time_buf[1024..1472]);
                for i in 0..128 {
                    self.overlap[448 + i] = self.time_buf[1472 + i] * short_cur[128 + i];
                }
                self.overlap[576..1024].fill(0.0);
            }
            WindowSequence::LongStop => {
                tbl.imdct_long.execute(spec, &mut self.time_buf);
                out[..448].copy_from_slice(&self.overlap[..448]);
                for i in 0..128 {
                    out[448 + i] = self.overlap[448 + i] + self.time_buf[448 + i] * short_prev[i];
                }
                for i in 576..1024 {
                    out[i] = self.overlap[i] + self.time_buf[i];
                }
                for i in 0..1024 {
                    self.overlap[i] = self.time_buf[1024 + i] * long_cur[1024 + i];
                }
            }
            WindowSequence::EightShort => {
                self.time_buf.fill(0.0);
                for w in 0..8 {
                    let left_win = if w == 0 { short_prev } else { short_cur };
                    tbl.imdct_short
                        .execute(&spec[w * 128..(w + 1) * 128], &mut self.short_buf);
                    let base = 448 + w * 128;
                    for i in 0..128 {
                        self.time_buf[base + i] += self.short_buf[i] * left_win[i];
                        self.time_buf[base + 128 + i] +=
                            self.short_buf[128 + i] * short_cur[128 + i];
                    }
                }
                for i in 0..1024 {
                    out[i] = self.overlap[i] + self.time_buf[i];
                }
                self.overlap.copy_from_slice(&self.time_buf[1024..2048]);
            }
        }

        self.prev_shape = cur_shape;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_imdct(spec: &[f32], out: &mut [f32]) {
        let n = out.len();
        let half = n / 2;
        let n0 = (half as f64 + 1.0) * 0.5;
        let scale = 2.0 / (n as f64);
        for (i, slot) in out.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for (k, &x) in spec.iter().enumerate() {
                let angle = (2.0 * PI / n as f64) * (i as f64 + n0) * (k as f64 + 0.5);
                acc += f64::from(x) * angle.cos();
            }
            *slot = (acc * scale) as f32;
        }
    }

    fn naive_mdct(input: &[f32], spec: &mut [f32]) {
        let n = input.len();
        let half = n / 2;
        let n0 = (half as f64 + 1.0) * 0.5;
        for (k, slot) in spec.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for (i, &x) in input.iter().enumerate() {
                let angle = (2.0 * PI / n as f64) * (i as f64 + n0) * (k as f64 + 0.5);
                acc += f64::from(x) * angle.cos();
            }
            *slot = (2.0 * acc) as f32;
        }
    }

    #[test]
    fn windows_satisfy_princen_bradley() {
        let tbl = tables();
        for w in &tbl.long_windows {
            for i in 0..1024 {
                let sum_sq = w[i] * w[i] + w[i + 1024] * w[i + 1024];
                assert!((sum_sq - 1.0).abs() < 1e-5, "long idx {i}: {sum_sq}");
            }
        }
        for w in &tbl.short_windows {
            for i in 0..128 {
                let sum_sq = w[i] * w[i] + w[i + 128] * w[i + 128];
                assert!((sum_sq - 1.0).abs() < 1e-5, "short idx {i}: {sum_sq}");
            }
        }
    }

    #[test]
    fn fast_imdct_matches_naive_long_and_short() {
        let tbl = tables();

        let mut short_spec = [0.0f32; 128];
        for (i, s) in short_spec.iter_mut().enumerate() {
            *s = ((i as f32 * 0.37).sin() * 100.0) + ((i as f32 * 1.13).cos() * 50.0);
        }
        let mut fast_short = [0.0f32; 256];
        let mut ref_short = [0.0f32; 256];
        tbl.imdct_short.execute(&short_spec, &mut fast_short);
        naive_imdct(&short_spec, &mut ref_short);
        let max_err_short = fast_short
            .iter()
            .zip(ref_short.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err_short < 1e-4, "short max_err = {max_err_short}");

        let mut long_spec = [0.0f32; 1024];
        for (i, s) in long_spec.iter_mut().enumerate() {
            *s = ((i as f32 * 0.19).sin() * 200.0) - ((i as f32 * 0.71).cos() * 80.0);
        }
        let mut fast_long = [0.0f32; 2048];
        let mut ref_long = [0.0f32; 2048];
        tbl.imdct_long.execute(&long_spec, &mut fast_long);
        naive_imdct(&long_spec, &mut ref_long);
        let max_err_long = fast_long
            .iter()
            .zip(ref_long.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err_long < 1e-3, "long max_err = {max_err_long}");
    }

    #[test]
    fn mdct_imdct_overlap_add_reconstructs_signal_across_window_switches() {
        let tbl = tables();
        let total_frames = 6usize;
        let signal: Vec<f32> = (0..(total_frames + 2) * 1024)
            .map(|i| {
                let t = i as f32 / 44_100.0;
                (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 12_000.0
                    + (2.0 * std::f32::consts::PI * 1234.0 * t).cos() * 4_000.0
            })
            .collect();

        let seqs = [
            (WindowSequence::OnlyLong, WindowShape::Sine),
            (WindowSequence::LongStart, WindowShape::Kbd),
            (WindowSequence::EightShort, WindowShape::Kbd),
            (WindowSequence::EightShort, WindowShape::Sine),
            (WindowSequence::LongStop, WindowShape::Kbd),
            (WindowSequence::OnlyLong, WindowShape::Sine),
        ];

        let mut fb = ChannelFilterbank::new();
        let mut prev_shape = WindowShape::Sine;
        for (frame_idx, &(seq, cur_shape)) in seqs.iter().enumerate() {
            let slice = &signal[frame_idx * 1024..frame_idx * 1024 + 2048];
            let long_prev = &tbl.long_windows[prev_shape as usize];
            let long_cur = &tbl.long_windows[cur_shape as usize];
            let short_prev = &tbl.short_windows[prev_shape as usize];
            let short_cur = &tbl.short_windows[cur_shape as usize];

            let mut spec = [0.0f32; 1024];
            match seq {
                WindowSequence::OnlyLong => {
                    let mut w = [0.0f32; 2048];
                    for i in 0..1024 {
                        w[i] = slice[i] * long_prev[i];
                        w[1024 + i] = slice[1024 + i] * long_cur[1024 + i];
                    }
                    naive_mdct(&w, &mut spec);
                }
                WindowSequence::LongStart => {
                    let mut w = [0.0f32; 2048];
                    for i in 0..1024 {
                        w[i] = slice[i] * long_prev[i];
                    }
                    w[1024..1472].copy_from_slice(&slice[1024..1472]);
                    for i in 0..128 {
                        w[1472 + i] = slice[1472 + i] * short_cur[128 + i];
                    }
                    naive_mdct(&w, &mut spec);
                }
                WindowSequence::LongStop => {
                    let mut w = [0.0f32; 2048];
                    for i in 0..128 {
                        w[448 + i] = slice[448 + i] * short_prev[i];
                    }
                    w[576..1024].copy_from_slice(&slice[576..1024]);
                    for i in 0..1024 {
                        w[1024 + i] = slice[1024 + i] * long_cur[1024 + i];
                    }
                    naive_mdct(&w, &mut spec);
                }
                WindowSequence::EightShort => {
                    for b in 0..8 {
                        let left_win = if b == 0 { short_prev } else { short_cur };
                        let mut w = [0.0f32; 256];
                        let base = 448 + b * 128;
                        for i in 0..128 {
                            w[i] = slice[base + i] * left_win[i];
                            w[128 + i] = slice[base + 128 + i] * short_cur[128 + i];
                        }
                        naive_mdct(&w, &mut spec[b * 128..(b + 1) * 128]);
                    }
                }
            }

            let mut out = [0.0f32; 1024];
            fb.synthesize(&spec, seq, cur_shape, &mut out);
            if frame_idx >= 1 {
                let expected = &signal[frame_idx * 1024..frame_idx * 1024 + 1024];
                let max_err = out
                    .iter()
                    .zip(expected.iter())
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                assert!(
                    max_err < 0.05,
                    "frame {frame_idx} ({seq:?}) max_err = {max_err}"
                );
            }
            prev_shape = cur_shape;
        }
    }
}
