use std::f32::consts::FRAC_PI_2;
use std::sync::OnceLock;

use crate::MovError;
use crate::bits::BitReader;

use super::filterbank::{WindowSequence, WindowShape};
use super::huffman::codebooks;
use super::tables::{TNS_MAX_BANDS_LONG, TNS_MAX_BANDS_SHORT, swb_offsets_long, swb_offsets_short};

pub const ZERO_HCB: u8 = 0;
pub const NOISE_HCB: u8 = 13;
pub const INTENSITY_HCB2: u8 = 14;
pub const INTENSITY_HCB: u8 = 15;

const MAX_GROUPS: usize = 8;
const MAX_SFB: usize = 51;
const MAX_TNS_FILTERS: usize = 3;
const MAX_TNS_ORDER: usize = 20;

#[derive(Clone)]
pub struct IcsInfo {
    pub window_sequence: WindowSequence,
    pub window_shape: WindowShape,
    pub max_sfb: usize,
    pub num_windows: usize,
    pub num_window_groups: usize,
    pub window_group_length: [usize; MAX_GROUPS],
    pub swb_offsets: &'static [u16],
}

impl IcsInfo {
    pub fn parse(reader: &mut BitReader<'_>, rate_index: usize) -> Result<Self, MovError> {
        let reserved = reader.read_bit()?;
        if reserved {
            return Err(MovError::Corrupt("non-zero ics_reserved_bit"));
        }
        let window_sequence = WindowSequence::from_bits(reader.read_bits(2)?);
        let window_shape = WindowShape::from_bit(reader.read_bit()?);

        if window_sequence.is_short() {
            let max_sfb = reader.read_bits(4)? as usize;
            let grouping = reader.read_bits(7)? as u8;
            let swb_offsets = swb_offsets_short(rate_index);
            let num_swb = swb_offsets.len() - 1;
            if max_sfb > num_swb {
                return Err(MovError::Corrupt("short max_sfb exceeds band count"));
            }

            let mut window_group_length = [0usize; MAX_GROUPS];
            let mut num_window_groups = 1usize;
            window_group_length[0] = 1;
            for w in 0..7 {
                if (grouping & (1 << (6 - w))) != 0 {
                    window_group_length[num_window_groups - 1] += 1;
                } else {
                    window_group_length[num_window_groups] = 1;
                    num_window_groups += 1;
                }
            }

            Ok(Self {
                window_sequence,
                window_shape,
                max_sfb,
                num_windows: 8,
                num_window_groups,
                window_group_length,
                swb_offsets,
            })
        } else {
            let max_sfb = reader.read_bits(6)? as usize;
            let predictor_data_present = reader.read_bit()?;
            if predictor_data_present {
                return Err(MovError::Unsupported("AAC Main predictor"));
            }
            let swb_offsets = swb_offsets_long(rate_index);
            let num_swb = swb_offsets.len() - 1;
            if max_sfb > num_swb {
                return Err(MovError::Corrupt("long max_sfb exceeds band count"));
            }

            let mut window_group_length = [0usize; MAX_GROUPS];
            window_group_length[0] = 1;

            Ok(Self {
                window_sequence,
                window_shape,
                max_sfb,
                num_windows: 1,
                num_window_groups: 1,
                window_group_length,
                swb_offsets,
            })
        }
    }
}

#[derive(Clone, Copy, Default)]
struct PulseData {
    present: bool,
    count: usize,
    start_sfb: usize,
    offsets: [usize; 4],
    amps: [i32; 4],
}

#[derive(Clone, Copy, Default)]
struct TnsFilter {
    length: usize,
    order: usize,
    direction: bool,
    lpc: [f32; MAX_TNS_ORDER + 1],
}

#[derive(Clone, Copy, Default)]
struct TnsWindow {
    n_filt: usize,
    filters: [TnsFilter; MAX_TNS_FILTERS],
}

#[derive(Clone)]
struct TnsData {
    present: bool,
    windows: [TnsWindow; MAX_GROUPS],
}

impl Default for TnsData {
    fn default() -> Self {
        Self {
            present: false,
            windows: [TnsWindow::default(); MAX_GROUPS],
        }
    }
}

pub struct ChannelStream {
    pub ics: IcsInfo,
    pub sfb_cb: [[u8; MAX_SFB]; MAX_GROUPS],
    pub scale_factors: [[i32; MAX_SFB]; MAX_GROUPS],
    tns: TnsData,
    pub spec: [f32; 1024],
}

fn iq_table() -> &'static [f32; 8192] {
    static TABLE: OnceLock<[f32; 8192]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0.0f32; 8192];
        for (i, slot) in t.iter_mut().enumerate() {
            *slot = (i as f64).powf(4.0 / 3.0) as f32;
        }
        t
    })
}

#[inline]
fn inv_quant(val: i32) -> f32 {
    if val == 0 {
        return 0.0;
    }
    let abs = val.unsigned_abs() as usize;
    let mag = if abs < 8192 {
        iq_table()[abs]
    } else {
        (abs as f32).powf(4.0 / 3.0)
    };
    if val < 0 { -mag } else { mag }
}

#[inline]
fn pow2_quarter(exp: i32) -> f32 {
    const FRAC: [f32; 4] = [1.0, 1.189_207_1, std::f32::consts::SQRT_2, 1.681_792_9];
    let q = exp.div_euclid(4);
    let r = exp.rem_euclid(4) as usize;
    if (-126..=127).contains(&q) {
        f32::from_bits(((127 + q) as u32) << 23) * FRAC[r]
    } else {
        2.0_f32.powf(0.25 * exp as f32)
    }
}

#[derive(Clone, Copy)]
pub struct NoiseRng {
    state: u32,
}

impl NoiseRng {
    pub fn new() -> Self {
        Self { state: 0x1f2e_3d4c }
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        self.state = self
            .state
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        (self.state as i32) as f32
    }
}

impl Default for NoiseRng {
    fn default() -> Self {
        Self::new()
    }
}

pub fn decode_ics(
    reader: &mut BitReader<'_>,
    rate_index: usize,
    common_ics: Option<IcsInfo>,
) -> Result<ChannelStream, MovError> {
    let global_gain = reader.read_bits(8)? as i32;
    let ics = match common_ics {
        Some(info) => info,
        None => IcsInfo::parse(reader, rate_index)?,
    };

    let sfb_cb = parse_section_data(reader, &ics)?;
    let scale_factors = parse_scale_factor_data(reader, &ics, &sfb_cb, global_gain)?;

    let pulse = if reader.read_bit()? {
        if ics.window_sequence.is_short() {
            return Err(MovError::Corrupt("pulse data in short window"));
        }
        parse_pulse_data(reader, &ics)?
    } else {
        PulseData::default()
    };

    let tns = if reader.read_bit()? {
        parse_tns_data(reader, &ics)?
    } else {
        TnsData::default()
    };

    let gain_control_present = reader.read_bit()?;
    if gain_control_present {
        return Err(MovError::Unsupported("AAC SSR gain control"));
    }

    let mut quant = [0i32; 1024];
    parse_spectral_data(reader, &ics, &sfb_cb, &mut quant)?;

    if pulse.present {
        apply_pulse_data(&pulse, &ics, &mut quant)?;
    }

    let mut spec = [0.0f32; 1024];
    dequantize_and_scale(&ics, &sfb_cb, &scale_factors, &quant, &mut spec);

    Ok(ChannelStream {
        ics,
        sfb_cb,
        scale_factors,
        tns,
        spec,
    })
}

fn parse_section_data(
    reader: &mut BitReader<'_>,
    ics: &IcsInfo,
) -> Result<[[u8; MAX_SFB]; MAX_GROUPS], MovError> {
    let mut sfb_cb = [[ZERO_HCB; MAX_SFB]; MAX_GROUPS];
    let sect_bits = if ics.window_sequence.is_short() { 3 } else { 5 };
    let sect_esc_val = (1usize << sect_bits) - 1;

    for sfb_row in sfb_cb.iter_mut().take(ics.num_window_groups) {
        let mut k = 0usize;
        while k < ics.max_sfb {
            let cb = reader.read_bits(4)? as u8;
            if cb == 12 {
                return Err(MovError::Corrupt("reserved Huffman codebook 12"));
            }
            let mut sect_len = 0usize;
            loop {
                let incr = reader.read_bits(sect_bits)? as usize;
                sect_len += incr;
                if k + sect_len > ics.max_sfb {
                    return Err(MovError::Corrupt("section length exceeds max_sfb"));
                }
                if incr < sect_esc_val {
                    break;
                }
            }
            if sect_len == 0 {
                return Err(MovError::Corrupt("zero-length section"));
            }
            for slot in &mut sfb_row[k..k + sect_len] {
                *slot = cb;
            }
            k += sect_len;
        }
    }

    Ok(sfb_cb)
}

fn parse_scale_factor_data(
    reader: &mut BitReader<'_>,
    ics: &IcsInfo,
    sfb_cb: &[[u8; MAX_SFB]; MAX_GROUPS],
    global_gain: i32,
) -> Result<[[i32; MAX_SFB]; MAX_GROUPS], MovError> {
    let sf_huff = &codebooks().sf;
    let mut scale_factors = [[0i32; MAX_SFB]; MAX_GROUPS];
    let mut sf = global_gain;
    let mut noise_energy = global_gain - 90;
    let mut is_position = 0i32;
    let mut noise_pcm_flag = true;

    for g in 0..ics.num_window_groups {
        for sfb in 0..ics.max_sfb {
            match sfb_cb[g][sfb] {
                ZERO_HCB => {}
                INTENSITY_HCB | INTENSITY_HCB2 => {
                    let dpcm = i32::from(sf_huff.decode(reader)?) - 60;
                    is_position += dpcm;
                    scale_factors[g][sfb] = is_position;
                }
                NOISE_HCB => {
                    let dpcm = if noise_pcm_flag {
                        noise_pcm_flag = false;
                        reader.read_bits(9)? as i32 - 256
                    } else {
                        i32::from(sf_huff.decode(reader)?) - 60
                    };
                    noise_energy += dpcm;
                    scale_factors[g][sfb] = noise_energy;
                }
                1..=11 => {
                    let dpcm = i32::from(sf_huff.decode(reader)?) - 60;
                    sf += dpcm;
                    if !(-100..=355).contains(&sf) {
                        return Err(MovError::Corrupt("scalefactor out of range"));
                    }
                    scale_factors[g][sfb] = sf;
                }
                _ => return Err(MovError::Corrupt("invalid section codebook")),
            }
        }
    }

    Ok(scale_factors)
}

fn parse_pulse_data(reader: &mut BitReader<'_>, ics: &IcsInfo) -> Result<PulseData, MovError> {
    let number_pulse = reader.read_bits(2)? as usize;
    let start_sfb = reader.read_bits(6)? as usize;
    let num_swb = ics.swb_offsets.len() - 1;
    if start_sfb >= num_swb {
        return Err(MovError::Corrupt("pulse_start_sfb out of range"));
    }

    let mut offsets = [0usize; 4];
    let mut amps = [0i32; 4];
    for i in 0..=number_pulse {
        offsets[i] = reader.read_bits(5)? as usize;
        amps[i] = reader.read_bits(4)? as i32;
    }

    Ok(PulseData {
        present: true,
        count: number_pulse + 1,
        start_sfb,
        offsets,
        amps,
    })
}

fn apply_pulse_data(
    pulse: &PulseData,
    ics: &IcsInfo,
    quant: &mut [i32; 1024],
) -> Result<(), MovError> {
    let mut k = usize::from(ics.swb_offsets[pulse.start_sfb]);
    for i in 0..pulse.count {
        k += pulse.offsets[i];
        if k >= 1024 {
            return Err(MovError::Corrupt("pulse bin offset exceeds 1024"));
        }
        if quant[k] > 0 {
            quant[k] += pulse.amps[i];
        } else {
            quant[k] -= pulse.amps[i];
        }
    }
    Ok(())
}

fn parse_tns_data(reader: &mut BitReader<'_>, ics: &IcsInfo) -> Result<TnsData, MovError> {
    let is_short = ics.window_sequence.is_short();
    let n_filt_bits = if is_short { 1 } else { 2 };
    let length_bits = if is_short { 4 } else { 6 };
    let order_bits = if is_short { 3 } else { 5 };
    let max_order = if is_short { 7 } else { MAX_TNS_ORDER };

    let mut tns = TnsData {
        present: true,
        windows: [TnsWindow::default(); MAX_GROUPS],
    };

    for win in tns.windows.iter_mut().take(ics.num_windows) {
        let n_filt = reader.read_bits(n_filt_bits)? as usize;
        win.n_filt = n_filt;
        if n_filt == 0 {
            continue;
        }
        let coef_res = reader.read_bit()?;
        let res_bits = if coef_res { 4u32 } else { 3u32 };
        let half_range = (1u32 << (res_bits - 1)) as f32;
        let iqfac = (half_range - 0.5) / FRAC_PI_2;
        let iqfac_m = (half_range + 0.5) / FRAC_PI_2;

        for slot in win.filters.iter_mut().take(n_filt) {
            let length = reader.read_bits(length_bits)? as usize;
            let order = reader.read_bits(order_bits)? as usize;
            if order > max_order {
                return Err(MovError::Corrupt("TNS filter order exceeds limit"));
            }

            let mut f = TnsFilter {
                length,
                order,
                direction: false,
                lpc: [0.0; MAX_TNS_ORDER + 1],
            };

            if order > 0 {
                f.direction = reader.read_bit()?;
                let coef_compress = reader.read_bit()?;
                let coef_len = res_bits - u32::from(coef_compress);

                let mut refl = [0.0f32; MAX_TNS_ORDER];
                for r in refl.iter_mut().take(order) {
                    let c = reader.read_signed_bits(coef_len)?;
                    let denom = if c >= 0 { iqfac } else { iqfac_m };
                    *r = (c as f32 / denom).sin();
                }

                let mut a = [0.0f32; MAX_TNS_ORDER + 1];
                let mut b = [0.0f32; MAX_TNS_ORDER + 1];
                a[0] = 1.0;
                for m in 1..=order {
                    b[0] = 1.0;
                    for i in 1..m {
                        b[i] = a[i] + refl[m - 1] * a[m - i];
                    }
                    b[m] = refl[m - 1];
                    a[..=m].copy_from_slice(&b[..=m]);
                }
                f.lpc[..=order].copy_from_slice(&a[..=order]);
            }

            *slot = f;
        }
    }

    Ok(tns)
}

pub fn apply_tns(ch: &mut ChannelStream, rate_index: usize) {
    if !ch.tns.present {
        return;
    }
    let is_short = ch.ics.window_sequence.is_short();
    let tns_max_bands = if is_short {
        TNS_MAX_BANDS_SHORT[rate_index]
    } else {
        TNS_MAX_BANDS_LONG[rate_index]
    };
    let num_swb = ch.ics.swb_offsets.len() - 1;
    let top_limit = ch.ics.max_sfb.min(tns_max_bands).min(num_swb);

    for w in 0..ch.ics.num_windows {
        let win = &ch.tns.windows[w];
        if win.n_filt == 0 {
            continue;
        }
        let spec_base = if is_short { w * 128 } else { 0 };
        let mut bottom = num_swb;

        for f in win.filters.iter().take(win.n_filt) {
            let top = bottom;
            bottom = top.saturating_sub(f.length);
            if f.order == 0 {
                continue;
            }
            let start = usize::from(ch.ics.swb_offsets[bottom.min(top_limit)]);
            let end = usize::from(ch.ics.swb_offsets[top.min(top_limit)]);
            if end <= start {
                continue;
            }
            let size = end - start;
            let (mut pos, inc): (isize, isize) = if f.direction {
                ((spec_base + end - 1) as isize, -1)
            } else {
                ((spec_base + start) as isize, 1)
            };

            let mut state = [0.0f32; MAX_TNS_ORDER];
            for _ in 0..size {
                let idx = pos as usize;
                let mut y = ch.spec[idx];
                for i in 0..f.order {
                    y -= f.lpc[i + 1] * state[i];
                }
                for i in (1..f.order).rev() {
                    state[i] = state[i - 1];
                }
                state[0] = y;
                ch.spec[idx] = y;
                pos += inc;
            }
        }
    }
}

fn read_escape(reader: &mut BitReader<'_>) -> Result<i32, MovError> {
    let mut n = 4u32;
    while reader.read_bit()? {
        n += 1;
        if n > 20 {
            return Err(MovError::Corrupt("AAC spectral escape overflow"));
        }
    }
    let word = reader.read_bits(n)?;
    Ok(((1u32 << n) + word) as i32)
}

fn parse_spectral_data(
    reader: &mut BitReader<'_>,
    ics: &IcsInfo,
    sfb_cb: &[[u8; MAX_SFB]; MAX_GROUPS],
    quant: &mut [i32; 1024],
) -> Result<(), MovError> {
    let spectral_tables = &codebooks().spectral;
    let is_short = ics.window_sequence.is_short();
    let mut win_start = 0usize;

    for g in 0..ics.num_window_groups {
        let group_len = ics.window_group_length[g];
        for sfb in 0..ics.max_sfb {
            let cb = sfb_cb[g][sfb];
            if !(1..=11).contains(&cb) {
                continue;
            }
            let table = &spectral_tables[(cb - 1) as usize];
            let start = usize::from(ics.swb_offsets[sfb]);
            let end = usize::from(ics.swb_offsets[sfb + 1]);

            for w in 0..group_len {
                let base = if is_short { (win_start + w) * 128 } else { 0 };
                let mut k = start;

                match cb {
                    1 | 2 => {
                        while k < end {
                            let idx = i32::from(table.decode(reader)?);
                            quant[base + k] = (idx / 27) - 1;
                            quant[base + k + 1] = ((idx / 9) % 3) - 1;
                            quant[base + k + 2] = ((idx / 3) % 3) - 1;
                            quant[base + k + 3] = (idx % 3) - 1;
                            k += 4;
                        }
                    }
                    3 | 4 => {
                        while k < end {
                            let idx = i32::from(table.decode(reader)?);
                            let mut vals = [idx / 27, (idx / 9) % 3, (idx / 3) % 3, idx % 3];
                            for v in &mut vals {
                                if *v != 0 && reader.read_bit()? {
                                    *v = -*v;
                                }
                            }
                            quant[base + k..base + k + 4].copy_from_slice(&vals);
                            k += 4;
                        }
                    }
                    5 | 6 => {
                        while k < end {
                            let idx = i32::from(table.decode(reader)?);
                            quant[base + k] = (idx / 9) - 4;
                            quant[base + k + 1] = (idx % 9) - 4;
                            k += 2;
                        }
                    }
                    7 | 8 => {
                        while k < end {
                            let idx = i32::from(table.decode(reader)?);
                            let mut y = idx / 8;
                            let mut z = idx % 8;
                            if y != 0 && reader.read_bit()? {
                                y = -y;
                            }
                            if z != 0 && reader.read_bit()? {
                                z = -z;
                            }
                            quant[base + k] = y;
                            quant[base + k + 1] = z;
                            k += 2;
                        }
                    }
                    9 | 10 => {
                        while k < end {
                            let idx = i32::from(table.decode(reader)?);
                            let mut y = idx / 13;
                            let mut z = idx % 13;
                            if y != 0 && reader.read_bit()? {
                                y = -y;
                            }
                            if z != 0 && reader.read_bit()? {
                                z = -z;
                            }
                            quant[base + k] = y;
                            quant[base + k + 1] = z;
                            k += 2;
                        }
                    }
                    11 => {
                        while k < end {
                            let idx = i32::from(table.decode(reader)?);
                            let mut y = idx / 17;
                            let mut z = idx % 17;
                            let sign_y = y != 0 && reader.read_bit()?;
                            let sign_z = z != 0 && reader.read_bit()?;
                            if y == 16 {
                                y = read_escape(reader)?;
                            }
                            if z == 16 {
                                z = read_escape(reader)?;
                            }
                            if sign_y {
                                y = -y;
                            }
                            if sign_z {
                                z = -z;
                            }
                            quant[base + k] = y;
                            quant[base + k + 1] = z;
                            k += 2;
                        }
                    }
                    _ => unreachable!(),
                }
            }
        }
        win_start += group_len;
    }

    Ok(())
}

fn dequantize_and_scale(
    ics: &IcsInfo,
    sfb_cb: &[[u8; MAX_SFB]; MAX_GROUPS],
    scale_factors: &[[i32; MAX_SFB]; MAX_GROUPS],
    quant: &[i32; 1024],
    spec: &mut [f32; 1024],
) {
    let is_short = ics.window_sequence.is_short();
    let mut win_start = 0usize;

    for g in 0..ics.num_window_groups {
        let group_len = ics.window_group_length[g];
        for sfb in 0..ics.max_sfb {
            let cb = sfb_cb[g][sfb];
            if !(1..=11).contains(&cb) {
                continue;
            }
            let gain = pow2_quarter(scale_factors[g][sfb] - 100);
            let start = usize::from(ics.swb_offsets[sfb]);
            let end = usize::from(ics.swb_offsets[sfb + 1]);

            for w in 0..group_len {
                let base = if is_short { (win_start + w) * 128 } else { 0 };
                for k in start..end {
                    let q = quant[base + k];
                    if q != 0 {
                        spec[base + k] = inv_quant(q) * gain;
                    }
                }
            }
        }
        win_start += group_len;
    }
}

fn fill_pns_band(spec: &mut [f32], noise_energy: i32, rng: &mut NoiseRng) {
    let mut energy = 0.0f32;
    for slot in spec.iter_mut() {
        let r = rng.next_f32();
        *slot = r;
        energy += r * r;
    }
    if energy > 0.0 {
        let scale = pow2_quarter(noise_energy) / energy.sqrt();
        for slot in spec.iter_mut() {
            *slot *= scale;
        }
    }
}

pub fn apply_pns_single(ch: &mut ChannelStream, rng: &mut NoiseRng) {
    let is_short = ch.ics.window_sequence.is_short();
    let mut win_start = 0usize;

    for g in 0..ch.ics.num_window_groups {
        let group_len = ch.ics.window_group_length[g];
        for sfb in 0..ch.ics.max_sfb {
            if ch.sfb_cb[g][sfb] != NOISE_HCB {
                continue;
            }
            let energy_sf = ch.scale_factors[g][sfb];
            let start = usize::from(ch.ics.swb_offsets[sfb]);
            let end = usize::from(ch.ics.swb_offsets[sfb + 1]);
            for w in 0..group_len {
                let base = if is_short { (win_start + w) * 128 } else { 0 };
                fill_pns_band(&mut ch.spec[base + start..base + end], energy_sf, rng);
            }
        }
        win_start += group_len;
    }
}

pub fn apply_stereo_tools(
    left: &mut ChannelStream,
    right: &mut ChannelStream,
    ms_mask_present: u8,
    ms_used: &[[bool; MAX_SFB]; MAX_GROUPS],
    rng: &mut NoiseRng,
) {
    let is_short = left.ics.window_sequence.is_short();
    let mut win_start = 0usize;

    for g in 0..left.ics.num_window_groups {
        let group_len = left.ics.window_group_length[g];
        for sfb in 0..left.ics.max_sfb {
            let l_cb = left.sfb_cb[g][sfb];
            let r_cb = right.sfb_cb[g][sfb];
            let start = usize::from(left.ics.swb_offsets[sfb]);
            let end = usize::from(left.ics.swb_offsets[sfb + 1]);
            let ms_bit = ms_mask_present == 1 && ms_used[g][sfb];

            if l_cb == NOISE_HCB && r_cb == NOISE_HCB && ms_bit {
                let l_sf = left.scale_factors[g][sfb];
                let r_sf = right.scale_factors[g][sfb];
                for w in 0..group_len {
                    let base = if is_short { (win_start + w) * 128 } else { 0 };
                    let mut energy = 0.0f32;
                    for k in start..end {
                        let r = rng.next_f32();
                        left.spec[base + k] = r;
                        right.spec[base + k] = r;
                        energy += r * r;
                    }
                    if energy > 0.0 {
                        let inv_norm = 1.0 / energy.sqrt();
                        let l_scale = pow2_quarter(l_sf) * inv_norm;
                        let r_scale = pow2_quarter(r_sf) * inv_norm;
                        for k in start..end {
                            left.spec[base + k] *= l_scale;
                            right.spec[base + k] *= r_scale;
                        }
                    }
                }
                continue;
            }

            if l_cb == NOISE_HCB {
                let l_sf = left.scale_factors[g][sfb];
                for w in 0..group_len {
                    let base = if is_short { (win_start + w) * 128 } else { 0 };
                    fill_pns_band(&mut left.spec[base + start..base + end], l_sf, rng);
                }
            }
            if r_cb == NOISE_HCB {
                let r_sf = right.scale_factors[g][sfb];
                for w in 0..group_len {
                    let base = if is_short { (win_start + w) * 128 } else { 0 };
                    fill_pns_band(&mut right.spec[base + start..base + end], r_sf, rng);
                }
            }

            let ms_active = ms_mask_present == 2 || ms_bit;
            let r_is_intensity = r_cb == INTENSITY_HCB || r_cb == INTENSITY_HCB2;
            let l_is_special = l_cb == NOISE_HCB || l_cb == INTENSITY_HCB || l_cb == INTENSITY_HCB2;

            if r_is_intensity {
                let dir = if r_cb == INTENSITY_HCB {
                    1.0f32
                } else {
                    -1.0f32
                };
                let invert = if ms_bit { -1.0f32 } else { 1.0f32 };
                let scale = dir * invert * pow2_quarter(-right.scale_factors[g][sfb]);
                for w in 0..group_len {
                    let base = if is_short { (win_start + w) * 128 } else { 0 };
                    for k in start..end {
                        right.spec[base + k] = left.spec[base + k] * scale;
                    }
                }
            } else if ms_active && !l_is_special && r_cb != NOISE_HCB {
                for w in 0..group_len {
                    let base = if is_short { (win_start + w) * 128 } else { 0 };
                    for k in start..end {
                        let m = left.spec[base + k];
                        let s = right.spec[base + k];
                        left.spec[base + k] = m + s;
                        right.spec[base + k] = m - s;
                    }
                }
            }
        }
        win_start += group_len;
    }
}
