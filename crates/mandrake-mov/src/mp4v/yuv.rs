#[inline(always)]
fn chroma_terms(cb: u8, cr: u8) -> (i32, i32, i32) {
    let d = i32::from(cb) - 128;
    let e = i32::from(cr) - 128;
    (
        104597 * e + 32768,
        -25675 * d - 53279 * e + 32768,
        132201 * d + 32768,
    )
}

#[inline(always)]
fn write_pixel(dst: &mut [u8], y_val: u8, r_c: i32, g_c: i32, b_c: i32) {
    let y_term = 76309 * (i32::from(y_val) - 16);
    dst[0] = ((y_term + r_c) >> 16).clamp(0, 255) as u8;
    dst[1] = ((y_term + g_c) >> 16).clamp(0, 255) as u8;
    dst[2] = ((y_term + b_c) >> 16).clamp(0, 255) as u8;
    dst[3] = 255;
}

#[allow(clippy::too_many_arguments)]
pub fn yuv420p_to_rgba(
    y_plane: &[u8],
    cb_plane: &[u8],
    cr_plane: &[u8],
    y_stride: usize,
    c_stride: usize,
    width: usize,
    height: usize,
    out_rgba: &mut Vec<u8>,
) {
    let row_bytes = width * 4;
    out_rgba.resize(row_bytes * height, 255);
    if width == 0 || height == 0 {
        return;
    }

    let pair_rows = height / 2;
    let pair_cols = width / 2;
    let chroma_w = width.div_ceil(2);
    let has_odd_x = (width & 1) != 0;

    for cy in 0..pair_rows {
        let y0 = cy * 2;
        let y_row0 = &y_plane[y0 * y_stride..y0 * y_stride + width];
        let y_row1 = &y_plane[(y0 + 1) * y_stride..(y0 + 1) * y_stride + width];
        let cb_row = &cb_plane[cy * c_stride..cy * c_stride + chroma_w];
        let cr_row = &cr_plane[cy * c_stride..cy * c_stride + chroma_w];
        let (dst_row0, dst_row1) =
            out_rgba[y0 * row_bytes..(y0 + 2) * row_bytes].split_at_mut(row_bytes);

        for cx in 0..pair_cols {
            let (r_c, g_c, b_c) = chroma_terms(cb_row[cx], cr_row[cx]);
            let x = cx * 2;
            let off = cx * 8;
            write_pixel(&mut dst_row0[off..off + 4], y_row0[x], r_c, g_c, b_c);
            write_pixel(
                &mut dst_row0[off + 4..off + 8],
                y_row0[x + 1],
                r_c,
                g_c,
                b_c,
            );
            write_pixel(&mut dst_row1[off..off + 4], y_row1[x], r_c, g_c, b_c);
            write_pixel(
                &mut dst_row1[off + 4..off + 8],
                y_row1[x + 1],
                r_c,
                g_c,
                b_c,
            );
        }

        if has_odd_x {
            let (r_c, g_c, b_c) = chroma_terms(cb_row[pair_cols], cr_row[pair_cols]);
            let x = width - 1;
            let off = x * 4;
            write_pixel(&mut dst_row0[off..off + 4], y_row0[x], r_c, g_c, b_c);
            write_pixel(&mut dst_row1[off..off + 4], y_row1[x], r_c, g_c, b_c);
        }
    }

    if (height & 1) != 0 {
        let y = height - 1;
        let cy = pair_rows;
        let y_row = &y_plane[y * y_stride..y * y_stride + width];
        let cb_row = &cb_plane[cy * c_stride..cy * c_stride + chroma_w];
        let cr_row = &cr_plane[cy * c_stride..cy * c_stride + chroma_w];
        let dst_row = &mut out_rgba[y * row_bytes..(y + 1) * row_bytes];

        for cx in 0..pair_cols {
            let (r_c, g_c, b_c) = chroma_terms(cb_row[cx], cr_row[cx]);
            let x = cx * 2;
            let off = cx * 8;
            write_pixel(&mut dst_row[off..off + 4], y_row[x], r_c, g_c, b_c);
            write_pixel(&mut dst_row[off + 4..off + 8], y_row[x + 1], r_c, g_c, b_c);
        }

        if has_odd_x {
            let (r_c, g_c, b_c) = chroma_terms(cb_row[pair_cols], cr_row[pair_cols]);
            let x = width - 1;
            let off = x * 4;
            write_pixel(&mut dst_row[off..off + 4], y_row[x], r_c, g_c, b_c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_yuv420p_to_rgba(
        y_plane: &[u8],
        cb_plane: &[u8],
        cr_plane: &[u8],
        y_stride: usize,
        c_stride: usize,
        width: usize,
        height: usize,
    ) -> Vec<u8> {
        let mut out = vec![255; width * height * 4];
        for y in 0..height {
            let cy = y >> 1;
            for x in 0..width {
                let c = i32::from(y_plane[y * y_stride + x]) - 16;
                let cx = x >> 1;
                let d = i32::from(cb_plane[cy * c_stride + cx]) - 128;
                let e = i32::from(cr_plane[cy * c_stride + cx]) - 128;
                let y_term = 76309 * c + 32768;
                let off = (y * width + x) * 4;
                out[off] = ((y_term + 104597 * e) >> 16).clamp(0, 255) as u8;
                out[off + 1] = ((y_term - 25675 * d - 53279 * e) >> 16).clamp(0, 255) as u8;
                out[off + 2] = ((y_term + 132201 * d) >> 16).clamp(0, 255) as u8;
                out[off + 3] = 255;
            }
        }
        out
    }

    #[test]
    fn block_2x2_matches_per_pixel_reference_for_even_and_odd_dims() {
        for &(w, h) in &[
            (1usize, 1usize),
            (2, 2),
            (16, 16),
            (17, 16),
            (16, 15),
            (17, 15),
            (20, 13),
        ] {
            let y_stride = w.div_ceil(16) * 16;
            let c_stride = w.div_ceil(16) * 8;
            let y_h = h.div_ceil(16) * 16;
            let c_h = h.div_ceil(16) * 8;
            let mut seed = 305_419_896u32 ^ ((w as u32) << 8) ^ (h as u32);
            let mut next_byte = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            };
            let y_plane: Vec<u8> = (0..y_stride * y_h).map(|_| next_byte()).collect();
            let cb_plane: Vec<u8> = (0..c_stride * c_h).map(|_| next_byte()).collect();
            let cr_plane: Vec<u8> = (0..c_stride * c_h).map(|_| next_byte()).collect();

            let expected =
                reference_yuv420p_to_rgba(&y_plane, &cb_plane, &cr_plane, y_stride, c_stride, w, h);
            let mut actual = Vec::new();
            yuv420p_to_rgba(
                &y_plane,
                &cb_plane,
                &cr_plane,
                y_stride,
                c_stride,
                w,
                h,
                &mut actual,
            );
            assert_eq!(actual, expected, "mismatch for {w}x{h}");
        }
    }
}
