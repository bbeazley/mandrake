const W1: i32 = 2841;
const W2: i32 = 2676;
const W3: i32 = 2408;
const W5: i32 = 1609;
const W6: i32 = 1108;
const W7: i32 = 565;

#[inline]
fn idct_row(blk: &mut [i32; 64], row_off: usize) {
    let x1 = blk[row_off + 4] << 11;
    let x2 = blk[row_off + 6];
    let x3 = blk[row_off + 2];
    let x4 = blk[row_off + 1];
    let x5 = blk[row_off + 7];
    let x6 = blk[row_off + 5];
    let x7 = blk[row_off + 3];

    if (x1 | x2 | x3 | x4 | x5 | x6 | x7) == 0 {
        let dc = blk[row_off] << 3;
        blk[row_off..row_off + 8].fill(dc);
        return;
    }

    let x0 = (blk[row_off] << 11) + 128;

    let x8 = W7 * (x4 + x5);
    let x4 = x8 + (W1 - W7) * x4;
    let x5 = x8 - (W1 + W7) * x5;
    let x8 = W3 * (x6 + x7);
    let x6 = x8 - (W3 - W5) * x6;
    let x7 = x8 - (W3 + W5) * x7;

    let x8 = x0 + x1;
    let x0 = x0 - x1;
    let x1 = W6 * (x3 + x2);
    let x2 = x1 - (W2 + W6) * x2;
    let x3 = x1 + (W2 - W6) * x3;
    let x1 = x4 + x6;
    let x4 = x4 - x6;
    let x6 = x5 + x7;
    let x5 = x5 - x7;

    let x7 = x8 + x3;
    let x8 = x8 - x3;
    let x3 = x0 + x2;
    let x0 = x0 - x2;
    let x2 = (181 * (x4 + x5) + 128) >> 8;
    let x4 = (181 * (x4 - x5) + 128) >> 8;

    blk[row_off] = (x7 + x1) >> 8;
    blk[row_off + 1] = (x3 + x2) >> 8;
    blk[row_off + 2] = (x0 + x4) >> 8;
    blk[row_off + 3] = (x8 + x6) >> 8;
    blk[row_off + 4] = (x8 - x6) >> 8;
    blk[row_off + 5] = (x0 - x4) >> 8;
    blk[row_off + 6] = (x3 - x2) >> 8;
    blk[row_off + 7] = (x7 - x1) >> 8;
}

#[inline]
fn idct_col(blk: &mut [i32; 64], col: usize) {
    let x1 = blk[col + 32] << 8;
    let x2 = blk[col + 48];
    let x3 = blk[col + 16];
    let x4 = blk[col + 8];
    let x5 = blk[col + 56];
    let x6 = blk[col + 40];
    let x7 = blk[col + 24];

    if (x1 | x2 | x3 | x4 | x5 | x6 | x7) == 0 {
        let dc = (blk[col] + 31) >> 6;
        for r in 0..8 {
            blk[col + r * 8] = dc;
        }
        return;
    }

    let x0 = (blk[col] << 8) + 8191;

    let x8 = W7 * (x4 + x5) + 4;
    let x4 = (x8 + (W1 - W7) * x4) >> 3;
    let x5 = (x8 - (W1 + W7) * x5) >> 3;
    let x8 = W3 * (x6 + x7) + 4;
    let x6 = (x8 - (W3 - W5) * x6) >> 3;
    let x7 = (x8 - (W3 + W5) * x7) >> 3;

    let x8 = x0 + x1;
    let x0 = x0 - x1;
    let x1 = W6 * (x3 + x2) + 4;
    let x2 = (x1 - (W2 + W6) * x2) >> 3;
    let x3 = (x1 + (W2 - W6) * x3) >> 3;
    let x1 = x4 + x6;
    let x4 = x4 - x6;
    let x6 = x5 + x7;
    let x5 = x5 - x7;

    let x7 = x8 + x3;
    let x8 = x8 - x3;
    let x3 = x0 + x2;
    let x0 = x0 - x2;
    let x2 = (181 * (x4 + x5) + 128) >> 8;
    let x4 = (181 * (x4 - x5) + 128) >> 8;

    blk[col] = (x7 + x1) >> 14;
    blk[col + 8] = (x3 + x2) >> 14;
    blk[col + 16] = (x0 + x4) >> 14;
    blk[col + 24] = (x8 + x6) >> 14;
    blk[col + 32] = (x8 - x6) >> 14;
    blk[col + 40] = (x0 - x4) >> 14;
    blk[col + 48] = (x3 - x2) >> 14;
    blk[col + 56] = (x7 - x1) >> 14;
}

pub fn idct_8x8(blk: &mut [i32; 64]) {
    for r in 0..8 {
        idct_row(blk, r * 8);
    }
    for c in 0..8 {
        idct_col(blk, c);
    }
}

pub fn idct_put(blk: &mut [i32; 64], dst: &mut [u8], stride: usize) {
    idct_8x8(blk);
    for r in 0..8 {
        let dst_row = &mut dst[r * stride..r * stride + 8];
        let src_row = &blk[r * 8..r * 8 + 8];
        for c in 0..8 {
            dst_row[c] = src_row[c].clamp(0, 255) as u8;
        }
    }
}

pub fn idct_add(blk: &mut [i32; 64], dst: &mut [u8], stride: usize) {
    idct_8x8(blk);
    for r in 0..8 {
        let dst_row = &mut dst[r * stride..r * stride + 8];
        let src_row = &blk[r * 8..r * 8 + 8];
        for c in 0..8 {
            dst_row[c] = (i32::from(dst_row[c]) + src_row[c]).clamp(0, 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_idct_f64(input: &[i32; 64]) -> [i32; 64] {
        let mut out = [0i32; 64];
        let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
        for y in 0..8 {
            for x in 0..8 {
                let mut sum = 0.0f64;
                for v in 0..8 {
                    let cv = if v == 0 { inv_sqrt2 } else { 1.0 };
                    let cos_v = ((2 * y + 1) as f64 * v as f64 * std::f64::consts::PI / 16.0).cos();
                    for u in 0..8 {
                        let cu = if u == 0 { inv_sqrt2 } else { 1.0 };
                        let cos_u =
                            ((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI / 16.0).cos();
                        sum += cu * cv * f64::from(input[v * 8 + u]) * cos_u * cos_v;
                    }
                }
                out[y * 8 + x] = (sum * 0.25).round() as i32;
            }
        }
        out
    }

    #[test]
    fn matches_reference_idct_on_all_basis_functions() {
        for idx in 0..64 {
            for val in [100, -100, 1024, -1024] {
                let mut input = [0i32; 64];
                input[idx] = val;
                let expected = reference_idct_f64(&input);
                let mut actual = input;
                idct_8x8(&mut actual);
                for i in 0..64 {
                    assert!(
                        (actual[i] - expected[i]).abs() <= 1,
                        "basis {idx} val {val} pos {i}: actual {} vs expected {}",
                        actual[i],
                        expected[i]
                    );
                }
            }
        }
    }

    #[test]
    fn passes_ieee1180_random_block_error_bounds() {
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        let mut max_err = 0i32;
        let mut sum_err = 0i64;
        let mut sum_sq = 0i64;
        let blocks = 500;
        for _ in 0..blocks {
            let mut input = [0i32; 64];
            for coeff in &mut input {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let r = ((state >> 33) % 512) as i32 - 256;
                *coeff = r;
            }
            let expected = reference_idct_f64(&input);
            let mut actual = input;
            idct_8x8(&mut actual);
            for i in 0..64 {
                let diff = actual[i] - expected[i];
                max_err = max_err.max(diff.abs());
                sum_err += i64::from(diff);
                sum_sq += i64::from(diff * diff);
            }
        }
        let n = (blocks * 64) as f64;
        let mean_err = (sum_err as f64 / n).abs();
        let mse = sum_sq as f64 / n;
        assert!(max_err <= 1, "max_err = {max_err}");
        assert!(mean_err <= 0.015, "mean_err = {mean_err}");
        assert!(mse <= 0.06, "mse = {mse}");
    }
}
