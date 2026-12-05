use super::tables::CHROMA_4MV_ROUNDTAB;

#[inline]
pub fn chroma_mv_1mv(mv: i32) -> i32 {
    (mv >> 1) | (mv & 1)
}

#[inline]
pub fn chroma_mv_4mv(mvs: [i32; 4]) -> i32 {
    let sum = mvs[0] + mvs[1] + mvs[2] + mvs[3];
    let abs = sum.abs();
    let mag = (abs / 16) * 2 + CHROMA_4MV_ROUNDTAB[(abs % 16) as usize];
    if sum < 0 { -mag } else { mag }
}

pub fn copy_block(
    src: &[u8],
    dst: &mut [u8],
    stride: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
) {
    for r in 0..h {
        let off = (y + r) * stride + x;
        dst[off..off + w].copy_from_slice(&src[off..off + w]);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn mc_block(
    ref_plane: &[u8],
    dst_plane: &mut [u8],
    plane_w: usize,
    plane_h: usize,
    dst_x: usize,
    dst_y: usize,
    block_w: usize,
    block_h: usize,
    mv_x: i32,
    mv_y: i32,
    rounding: u8,
) {
    let r = u32::from(rounding & 1);
    let dx = (mv_x & 1) != 0;
    let dy = (mv_y & 1) != 0;
    let src_x = dst_x as i32 + (mv_x >> 1);
    let src_y = dst_y as i32 + (mv_y >> 1);

    let max_x = src_x + block_w as i32 + i32::from(dx);
    let max_y = src_y + block_h as i32 + i32::from(dy);
    let in_bounds = src_x >= 0 && src_y >= 0 && max_x <= plane_w as i32 && max_y <= plane_h as i32;

    if in_bounds {
        let sx = src_x as usize;
        let sy = src_y as usize;
        match (dx, dy) {
            (false, false) => {
                for row in 0..block_h {
                    let s_off = (sy + row) * plane_w + sx;
                    let d_off = (dst_y + row) * plane_w + dst_x;
                    dst_plane[d_off..d_off + block_w]
                        .copy_from_slice(&ref_plane[s_off..s_off + block_w]);
                }
            }
            (true, false) => {
                let bias = 1 - r;
                for row in 0..block_h {
                    let s_off = (sy + row) * plane_w + sx;
                    let d_off = (dst_y + row) * plane_w + dst_x;
                    let src_row = &ref_plane[s_off..s_off + block_w + 1];
                    let dst_row = &mut dst_plane[d_off..d_off + block_w];
                    for col in 0..block_w {
                        let a = u32::from(src_row[col]);
                        let b = u32::from(src_row[col + 1]);
                        dst_row[col] = ((a + b + bias) >> 1) as u8;
                    }
                }
            }
            (false, true) => {
                let bias = 1 - r;
                for row in 0..block_h {
                    let s0 = (sy + row) * plane_w + sx;
                    let s1 = s0 + plane_w;
                    let d_off = (dst_y + row) * plane_w + dst_x;
                    let r0 = &ref_plane[s0..s0 + block_w];
                    let r1 = &ref_plane[s1..s1 + block_w];
                    let dst_row = &mut dst_plane[d_off..d_off + block_w];
                    for col in 0..block_w {
                        let a = u32::from(r0[col]);
                        let c = u32::from(r1[col]);
                        dst_row[col] = ((a + c + bias) >> 1) as u8;
                    }
                }
            }
            (true, true) => {
                let bias = 2 - r;
                for row in 0..block_h {
                    let s0 = (sy + row) * plane_w + sx;
                    let s1 = s0 + plane_w;
                    let d_off = (dst_y + row) * plane_w + dst_x;
                    let r0 = &ref_plane[s0..s0 + block_w + 1];
                    let r1 = &ref_plane[s1..s1 + block_w + 1];
                    let dst_row = &mut dst_plane[d_off..d_off + block_w];
                    for col in 0..block_w {
                        let a = u32::from(r0[col]);
                        let b = u32::from(r0[col + 1]);
                        let c = u32::from(r1[col]);
                        let d = u32::from(r1[col + 1]);
                        dst_row[col] = ((a + b + c + d + bias) >> 2) as u8;
                    }
                }
            }
        }
        return;
    }

    let max_px_x = (plane_w - 1) as i32;
    let max_px_y = (plane_h - 1) as i32;
    let sample = |px: i32, py: i32| -> u32 {
        let cx = px.clamp(0, max_px_x) as usize;
        let cy = py.clamp(0, max_px_y) as usize;
        u32::from(ref_plane[cy * plane_w + cx])
    };

    match (dx, dy) {
        (false, false) => {
            for row in 0..block_h {
                let py = src_y + row as i32;
                let d_off = (dst_y + row) * plane_w + dst_x;
                for col in 0..block_w {
                    dst_plane[d_off + col] = sample(src_x + col as i32, py) as u8;
                }
            }
        }
        (true, false) => {
            let bias = 1 - r;
            for row in 0..block_h {
                let py = src_y + row as i32;
                let d_off = (dst_y + row) * plane_w + dst_x;
                for col in 0..block_w {
                    let px = src_x + col as i32;
                    let a = sample(px, py);
                    let b = sample(px + 1, py);
                    dst_plane[d_off + col] = ((a + b + bias) >> 1) as u8;
                }
            }
        }
        (false, true) => {
            let bias = 1 - r;
            for row in 0..block_h {
                let py = src_y + row as i32;
                let d_off = (dst_y + row) * plane_w + dst_x;
                for col in 0..block_w {
                    let px = src_x + col as i32;
                    let a = sample(px, py);
                    let c = sample(px, py + 1);
                    dst_plane[d_off + col] = ((a + c + bias) >> 1) as u8;
                }
            }
        }
        (true, true) => {
            let bias = 2 - r;
            for row in 0..block_h {
                let py = src_y + row as i32;
                let d_off = (dst_y + row) * plane_w + dst_x;
                for col in 0..block_w {
                    let px = src_x + col as i32;
                    let a = sample(px, py);
                    let b = sample(px + 1, py);
                    let c = sample(px, py + 1);
                    let d = sample(px + 1, py + 1);
                    dst_plane[d_off + col] = ((a + b + c + d + bias) >> 2) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chroma_mv_1mv_matches_iso_table_7_5() {
        let cases = [
            (-8, -4),
            (-7, -3),
            (-6, -3),
            (-5, -3),
            (-4, -2),
            (-3, -1),
            (-2, -1),
            (-1, -1),
            (0, 0),
            (1, 1),
            (2, 1),
            (3, 1),
            (4, 2),
            (5, 3),
            (6, 3),
            (7, 3),
            (8, 4),
        ];
        for (luma, expected) in cases {
            assert_eq!(chroma_mv_1mv(luma), expected, "luma={luma}");
        }
    }

    #[test]
    fn chroma_mv_4mv_matches_iso_table_7_6() {
        assert_eq!(chroma_mv_4mv([0, 0, 0, 0]), 0);
        assert_eq!(chroma_mv_4mv([1, 1, 0, 0]), 0);
        assert_eq!(chroma_mv_4mv([1, 1, 1, 0]), 1);
        assert_eq!(chroma_mv_4mv([2, 2, 2, 2]), 1);
        assert_eq!(chroma_mv_4mv([4, 3, 3, 3]), 1);
        assert_eq!(chroma_mv_4mv([4, 4, 3, 3]), 2);
        assert_eq!(chroma_mv_4mv([4, 4, 4, 4]), 2);
        assert_eq!(chroma_mv_4mv([-1, -1, 0, 0]), 0);
        assert_eq!(chroma_mv_4mv([-1, -1, -1, 0]), -1);
        assert_eq!(chroma_mv_4mv([-4, -4, -3, -3]), -2);
    }

    #[test]
    fn half_pel_mc_respects_rounding_and_edge_clamping() {
        let mut ref_p = vec![0u8; 16 * 16];
        for y in 0..16 {
            for x in 0..16 {
                ref_p[y * 16 + x] = (x * 10 + y) as u8;
            }
        }
        let mut dst = vec![0u8; 16 * 16];

        mc_block(&ref_p, &mut dst, 16, 16, 0, 0, 8, 8, 1, 1, 0);
        assert_eq!(dst[0], ((10 + 1 + 11 + 2) >> 2) as u8);

        mc_block(&ref_p, &mut dst, 16, 16, 0, 0, 8, 8, 1, 1, 1);
        assert_eq!(dst[0], ((10 + 1 + 11 + 1) >> 2) as u8);

        mc_block(&ref_p, &mut dst, 16, 16, 0, 0, 8, 8, -20, -20, 0);
        assert_eq!(dst[0], ref_p[0]);
    }
}
