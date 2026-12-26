use super::{DARKEN_FLOOR, OverlayMode, PixelRect, ShadeOverlay, WORLD_UNITS_PER_PIXEL_SHIFT};

const STACK_FALLBACK_CARRY_LEN: usize = 257;

pub(super) struct FilteredWindow {
    pub stride: usize,
    pub dst_row_base: usize,
    pub r0: usize,
    pub r1: usize,
    pub c0: usize,
    pub visible: usize,
    pub fx: i32,
    pub fy: i32,
    pub intensity: i32,
    pub lighten: bool,
}

struct FallbackWindow {
    stride: usize,
    dst_row_base: usize,
    r0: i32,
    r1: i32,
    c0: i32,
    c1: i32,
    fx: i32,
    fy: i32,
    intensity: i32,
    lighten: bool,
}

impl ShadeOverlay<'_> {
    pub fn rasterize(&self, buf: &mut [u8], window: PixelRect) {
        self.rasterize_with(buf, window, &mut Vec::new());
    }

    pub(super) fn rasterize_with(&self, buf: &mut [u8], window: PixelRect, row_hv: &mut Vec<i16>) {
        let (w, h) = (i32::from(self.width), i32::from(self.height));
        if w <= 0 || h <= 0 {
            return;
        }
        let px = self.x >> WORLD_UNITS_PER_PIXEL_SHIFT;
        let py = self.y >> WORLD_UNITS_PER_PIXEL_SHIFT;
        let clip = |first: i32, origin: u32, size: u32, len: i32| -> (i32, i32) {
            let lo = i64::from(origin) - i64::from(first);
            let hi = lo + i64::from(size);
            (
                lo.clamp(0, i64::from(len)) as i32,
                hi.clamp(0, i64::from(len)) as i32,
            )
        };
        let (c0, c1) = clip(px, window.x, window.width, w);
        let (r0, r1) = clip(py, window.y, window.height, h);
        if c0 >= c1 || r0 >= r1 {
            return;
        }
        let stride = window.width as usize;
        let dst_col = (px + c0 - window.x as i32) as usize;
        let dst_row_base = (py + r0 - window.y as i32) as usize * stride + dst_col;
        let visible = (c1 - c0) as usize;
        let row_bytes_i = i32::from(self.row_bytes);
        let in_bounds = row_bytes_i >= 0
            && (r1 - 1) as usize * row_bytes_i as usize + c1 as usize <= self.pixels.len();

        match self.mode {
            OverlayMode::Min => {
                if in_bounds {
                    let rb = row_bytes_i as usize;
                    let c0u = c0 as usize;
                    let c1u = c1 as usize;
                    for (ri, r) in (r0..r1).enumerate() {
                        let o = dst_row_base + ri * stride;
                        let src_row = &self.pixels[r as usize * rb + c0u..r as usize * rb + c1u];
                        for (d, &s) in buf[o..o + visible].iter_mut().zip(src_row) {
                            *d = (*d).min(s);
                        }
                    }
                } else {
                    let row_bytes = self.row_bytes as isize;
                    for (ri, r) in (r0..r1).enumerate() {
                        let o = dst_row_base + ri * stride;
                        for (c, d) in (c0..c1).zip(&mut buf[o..o + visible]) {
                            let idx = r as isize * row_bytes + c as isize;
                            let s = usize::try_from(idx)
                                .ok()
                                .and_then(|idx| self.pixels.get(idx))
                                .copied()
                                .unwrap_or(0);
                            *d = (*d).min(s);
                        }
                    }
                }
            }
            OverlayMode::Darken | OverlayMode::Lighten => {
                if self.intensity == 0 {
                    return;
                }
                let fx = !self.x & 0x3f;
                let fy = !self.y & 0x3f;
                let intensity = i32::from(self.intensity);
                let lighten = self.mode == OverlayMode::Lighten;
                if in_bounds {
                    let rb = row_bytes_i as usize;
                    let win = FilteredWindow {
                        stride,
                        dst_row_base,
                        r0: r0 as usize,
                        r1: r1 as usize,
                        c0: c0 as usize,
                        visible,
                        fx,
                        fy,
                        intensity,
                        lighten,
                    };
                    row_hv.clear();
                    row_hv.resize(visible, 0);
                    #[cfg(target_arch = "x86_64")]
                    if visible >= 8 && std::arch::is_x86_feature_detected!("avx2") {
                        unsafe {
                            rasterize_filtered_avx2(self.pixels, rb, buf, &win, row_hv);
                        }
                        return;
                    }
                    rasterize_filtered_scalar(self.pixels, rb, buf, &win, row_hv);
                } else {
                    let win = FallbackWindow {
                        stride,
                        dst_row_base,
                        r0,
                        r1,
                        c0,
                        c1,
                        fx,
                        fy,
                        intensity,
                        lighten,
                    };
                    self.rasterize_filtered_fallback(buf, &win);
                }
            }
        }
    }

    fn rasterize_filtered_fallback(&self, buf: &mut [u8], win: &FallbackWindow) {
        let row_bytes = self.row_bytes as isize;
        let visible = (win.c1 - win.c0) as usize;
        let (cs, rs) = ((win.c0 - 1).max(0), (win.r0 - 1).max(0));
        let carry_len = (win.c1 - cs) as usize;
        let mut stack_carry = [0i32; STACK_FALLBACK_CARRY_LEN];
        let mut heap_carry;
        let row_carry: &mut [i32] = if carry_len <= STACK_FALLBACK_CARRY_LEN {
            &mut stack_carry[..carry_len]
        } else {
            heap_carry = vec![0i32; carry_len];
            &mut heap_carry
        };
        for r in rs..win.r1 {
            let mut col_carry = 0i32;
            let o = win.dst_row_base + (r.max(win.r0) - win.r0) as usize * win.stride;
            let out = &mut buf[o..o + visible];
            for c in cs..win.c1 {
                let idx = r as isize * row_bytes + c as isize;
                let s = usize::try_from(idx)
                    .ok()
                    .and_then(|idx| self.pixels.get(idx))
                    .map_or(0, |&p| i32::from(p));
                let a = (s * win.intensity) >> 16;
                let hs = win.fx * a;
                let hv = hs + col_carry;
                col_carry = 63 * a - hs;
                let vs = win.fy * hv;
                let carry = &mut row_carry[(c - cs) as usize];
                let v = (*carry + vs) >> 12;
                *carry = 63 * hv - vs;
                if r < win.r0 || c < win.c0 {
                    continue;
                }
                let d = &mut out[(c - win.c0) as usize];
                let shade = i32::from(*d);
                if win.lighten {
                    *d = (shade + v).min(255) as u8;
                } else if a != 0 {
                    *d = (((255 - v) * shade) >> 8).max(DARKEN_FLOOR).min(shade) as u8;
                }
            }
        }
    }
}

pub(super) fn rasterize_filtered_scalar(
    pixels: &[u8],
    rb: usize,
    buf: &mut [u8],
    win: &FilteredWindow,
    row_hv: &mut [i16],
) {
    let inv_fx = 63 - win.fx;
    let inv_fy = 63 - win.fy;
    if win.r0 > 0 {
        let src_row = &pixels[(win.r0 - 1) * rb..(win.r0 - 1) * rb + win.c0 + win.visible];
        let mut a_left = if win.c0 > 0 {
            (i32::from(src_row[win.c0 - 1]) * win.intensity) >> 16
        } else {
            0
        };
        for (hv_out, &s) in row_hv
            .iter_mut()
            .zip(&src_row[win.c0..win.c0 + win.visible])
        {
            let a = (i32::from(s) * win.intensity) >> 16;
            *hv_out = (win.fx * a + inv_fx * a_left) as i16;
            a_left = a;
        }
    }
    if win.lighten {
        for (ri, r) in (win.r0..win.r1).enumerate() {
            let src_row = &pixels[r * rb..r * rb + win.c0 + win.visible];
            let out = &mut buf[win.dst_row_base + ri * win.stride
                ..win.dst_row_base + ri * win.stride + win.visible];
            let mut a_left = if win.c0 > 0 {
                (i32::from(src_row[win.c0 - 1]) * win.intensity) >> 16
            } else {
                0
            };
            for ((d, hv_slot), &s) in out
                .iter_mut()
                .zip(row_hv.iter_mut())
                .zip(&src_row[win.c0..win.c0 + win.visible])
            {
                let a = (i32::from(s) * win.intensity) >> 16;
                let hv = win.fx * a + inv_fx * a_left;
                a_left = a;
                let hv_prev = i32::from(*hv_slot);
                *hv_slot = hv as i16;
                let v = (inv_fy * hv_prev + win.fy * hv) >> 12;
                if v != 0 {
                    *d = (i32::from(*d) + v).min(255) as u8;
                }
            }
        }
    } else {
        for (ri, r) in (win.r0..win.r1).enumerate() {
            let src_row = &pixels[r * rb..r * rb + win.c0 + win.visible];
            let out = &mut buf[win.dst_row_base + ri * win.stride
                ..win.dst_row_base + ri * win.stride + win.visible];
            let mut a_left = if win.c0 > 0 {
                (i32::from(src_row[win.c0 - 1]) * win.intensity) >> 16
            } else {
                0
            };
            for ((d, hv_slot), &s) in out
                .iter_mut()
                .zip(row_hv.iter_mut())
                .zip(&src_row[win.c0..win.c0 + win.visible])
            {
                let a = (i32::from(s) * win.intensity) >> 16;
                let hv = win.fx * a + inv_fx * a_left;
                a_left = a;
                let hv_prev = i32::from(*hv_slot);
                *hv_slot = hv as i16;
                if a != 0 {
                    let v = (inv_fy * hv_prev + win.fy * hv) >> 12;
                    let shade = i32::from(*d);
                    *d = (((255 - v) * shade) >> 8).max(DARKEN_FLOOR).min(shade) as u8;
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn rasterize_filtered_avx2(
    pixels: &[u8],
    rb: usize,
    buf: &mut [u8],
    win: &FilteredWindow,
    row_hv: &mut [i16],
) {
    use std::arch::x86_64::*;

    let inv_fx = 63 - win.fx;
    let inv_fy = 63 - win.fy;
    let v_int = _mm256_set1_epi16(win.intensity as i16);
    let v_fx = _mm256_set1_epi16(win.fx as i16);
    let v_inv_fx = _mm256_set1_epi16(inv_fx as i16);
    let v_fy_pair = _mm256_set1_epi32((win.fy << 16) | inv_fy);
    let v_255 = _mm256_set1_epi16(255);
    let v_64 = _mm256_set1_epi16(DARKEN_FLOOR as i16);
    let v_zero = _mm256_setzero_si256();

    let s_int = _mm_set1_epi16(win.intensity as i16);
    let s_fx = _mm_set1_epi16(win.fx as i16);
    let s_inv_fx = _mm_set1_epi16(inv_fx as i16);
    let s_fy_pair = _mm_set1_epi32((win.fy << 16) | inv_fy);
    let s_255 = _mm_set1_epi16(255);
    let s_64 = _mm_set1_epi16(DARKEN_FLOOR as i16);
    let s_zero = _mm_setzero_si128();

    let start = usize::from(win.c0 == 0);
    let px_ptr = pixels.as_ptr();
    let hv_ptr = row_hv.as_mut_ptr();

    if win.r0 > 0 {
        let src_row = unsafe { px_ptr.add((win.r0 - 1) * rb) };
        if win.c0 == 0 {
            let a = (i32::from(unsafe { *src_row }) * win.intensity) >> 16;
            unsafe { *hv_ptr = (win.fx * a) as i16 };
        }
        let mut j = start;
        while j + 16 <= win.visible {
            unsafe {
                let src_cur = _mm256_cvtepu8_epi16(_mm_loadu_si128(
                    src_row.add(win.c0 + j) as *const __m128i
                ));
                let src_left = _mm256_cvtepu8_epi16(_mm_loadu_si128(
                    src_row.add(win.c0 + j - 1) as *const __m128i
                ));
                let a_cur = _mm256_mulhi_epu16(src_cur, v_int);
                let a_left = _mm256_mulhi_epu16(src_left, v_int);
                let hv = _mm256_add_epi16(
                    _mm256_mullo_epi16(a_cur, v_fx),
                    _mm256_mullo_epi16(a_left, v_inv_fx),
                );
                _mm256_storeu_si256(hv_ptr.add(j) as *mut __m256i, hv);
            }
            j += 16;
        }
        if j + 8 <= win.visible {
            unsafe {
                let src_cur =
                    _mm_cvtepu8_epi16(_mm_loadl_epi64(src_row.add(win.c0 + j) as *const __m128i));
                let src_left = _mm_cvtepu8_epi16(_mm_loadl_epi64(
                    src_row.add(win.c0 + j - 1) as *const __m128i
                ));
                let a_cur = _mm_mulhi_epu16(src_cur, s_int);
                let a_left = _mm_mulhi_epu16(src_left, s_int);
                let hv = _mm_add_epi16(
                    _mm_mullo_epi16(a_cur, s_fx),
                    _mm_mullo_epi16(a_left, s_inv_fx),
                );
                _mm_storeu_si128(hv_ptr.add(j) as *mut __m128i, hv);
            }
            j += 8;
        }
        while j < win.visible {
            unsafe {
                let a_cur = (i32::from(*src_row.add(win.c0 + j)) * win.intensity) >> 16;
                let a_left = (i32::from(*src_row.add(win.c0 + j - 1)) * win.intensity) >> 16;
                *hv_ptr.add(j) = (win.fx * a_cur + inv_fx * a_left) as i16;
            }
            j += 1;
        }
    }

    for (ri, r) in (win.r0..win.r1).enumerate() {
        let src_row = unsafe { px_ptr.add(r * rb) };
        let out_slice = &mut buf
            [win.dst_row_base + ri * win.stride..win.dst_row_base + ri * win.stride + win.visible];
        let out_ptr = out_slice.as_mut_ptr();

        if win.c0 == 0 {
            unsafe {
                let a = (i32::from(*src_row) * win.intensity) >> 16;
                let hv = win.fx * a;
                let hv_prev = i32::from(*hv_ptr);
                *hv_ptr = hv as i16;
                if win.lighten {
                    let v = (inv_fy * hv_prev + win.fy * hv) >> 12;
                    if v != 0 {
                        *out_ptr = (i32::from(*out_ptr) + v).min(255) as u8;
                    }
                } else if a != 0 {
                    let v = (inv_fy * hv_prev + win.fy * hv) >> 12;
                    let shade = i32::from(*out_ptr);
                    *out_ptr = (((255 - v) * shade) >> 8).max(DARKEN_FLOOR).min(shade) as u8;
                }
            }
        }

        let mut j = start;
        if win.lighten {
            while j + 16 <= win.visible {
                unsafe {
                    let src_cur = _mm256_cvtepu8_epi16(_mm_loadu_si128(
                        src_row.add(win.c0 + j) as *const __m128i
                    ));
                    let src_left = _mm256_cvtepu8_epi16(_mm_loadu_si128(
                        src_row.add(win.c0 + j - 1) as *const __m128i,
                    ));
                    let a_cur = _mm256_mulhi_epu16(src_cur, v_int);
                    let a_left = _mm256_mulhi_epu16(src_left, v_int);
                    let hv = _mm256_add_epi16(
                        _mm256_mullo_epi16(a_cur, v_fx),
                        _mm256_mullo_epi16(a_left, v_inv_fx),
                    );
                    let hv_prev = _mm256_loadu_si256(hv_ptr.add(j) as *const __m256i);
                    _mm256_storeu_si256(hv_ptr.add(j) as *mut __m256i, hv);
                    let both = _mm256_or_si256(hv, hv_prev);
                    if _mm256_testz_si256(both, both) == 0 {
                        let lo = _mm256_srai_epi32(
                            _mm256_madd_epi16(_mm256_unpacklo_epi16(hv_prev, hv), v_fy_pair),
                            12,
                        );
                        let hi = _mm256_srai_epi32(
                            _mm256_madd_epi16(_mm256_unpackhi_epi16(hv_prev, hv), v_fy_pair),
                            12,
                        );
                        let v = _mm256_packus_epi32(lo, hi);
                        let shade =
                            _mm256_cvtepu8_epi16(_mm_loadu_si128(out_ptr.add(j) as *const __m128i));
                        let res = _mm256_min_epi16(_mm256_add_epi16(shade, v), v_255);
                        let packed = _mm256_packus_epi16(res, res);
                        let ordered = _mm256_permute4x64_epi64(packed, 0b11_01_10_00);
                        _mm_storeu_si128(
                            out_ptr.add(j) as *mut __m128i,
                            _mm256_castsi256_si128(ordered),
                        );
                    }
                }
                j += 16;
            }
            if j + 8 <= win.visible {
                unsafe {
                    let src_cur = _mm_cvtepu8_epi16(_mm_loadl_epi64(
                        src_row.add(win.c0 + j) as *const __m128i
                    ));
                    let src_left = _mm_cvtepu8_epi16(_mm_loadl_epi64(
                        src_row.add(win.c0 + j - 1) as *const __m128i
                    ));
                    let a_cur = _mm_mulhi_epu16(src_cur, s_int);
                    let a_left = _mm_mulhi_epu16(src_left, s_int);
                    let hv = _mm_add_epi16(
                        _mm_mullo_epi16(a_cur, s_fx),
                        _mm_mullo_epi16(a_left, s_inv_fx),
                    );
                    let hv_prev = _mm_loadu_si128(hv_ptr.add(j) as *const __m128i);
                    _mm_storeu_si128(hv_ptr.add(j) as *mut __m128i, hv);
                    let both = _mm_or_si128(hv, hv_prev);
                    if _mm_testz_si128(both, both) == 0 {
                        let lo = _mm_srai_epi32(
                            _mm_madd_epi16(_mm_unpacklo_epi16(hv_prev, hv), s_fy_pair),
                            12,
                        );
                        let hi = _mm_srai_epi32(
                            _mm_madd_epi16(_mm_unpackhi_epi16(hv_prev, hv), s_fy_pair),
                            12,
                        );
                        let v = _mm_packus_epi32(lo, hi);
                        let shade =
                            _mm_cvtepu8_epi16(_mm_loadl_epi64(out_ptr.add(j) as *const __m128i));
                        let res = _mm_min_epi16(_mm_add_epi16(shade, v), s_255);
                        let packed = _mm_packus_epi16(res, res);
                        _mm_storel_epi64(out_ptr.add(j) as *mut __m128i, packed);
                    }
                }
                j += 8;
            }
            while j < win.visible {
                unsafe {
                    let a_cur = (i32::from(*src_row.add(win.c0 + j)) * win.intensity) >> 16;
                    let a_left = (i32::from(*src_row.add(win.c0 + j - 1)) * win.intensity) >> 16;
                    let hv = win.fx * a_cur + inv_fx * a_left;
                    let hv_prev = i32::from(*hv_ptr.add(j));
                    *hv_ptr.add(j) = hv as i16;
                    let v = (inv_fy * hv_prev + win.fy * hv) >> 12;
                    if v != 0 {
                        let d = out_ptr.add(j);
                        *d = (i32::from(*d) + v).min(255) as u8;
                    }
                }
                j += 1;
            }
        } else {
            while j + 16 <= win.visible {
                unsafe {
                    let src_cur = _mm256_cvtepu8_epi16(_mm_loadu_si128(
                        src_row.add(win.c0 + j) as *const __m128i
                    ));
                    let src_left = _mm256_cvtepu8_epi16(_mm_loadu_si128(
                        src_row.add(win.c0 + j - 1) as *const __m128i,
                    ));
                    let a_cur = _mm256_mulhi_epu16(src_cur, v_int);
                    let a_left = _mm256_mulhi_epu16(src_left, v_int);
                    let hv = _mm256_add_epi16(
                        _mm256_mullo_epi16(a_cur, v_fx),
                        _mm256_mullo_epi16(a_left, v_inv_fx),
                    );
                    let hv_prev = _mm256_loadu_si256(hv_ptr.add(j) as *const __m256i);
                    _mm256_storeu_si256(hv_ptr.add(j) as *mut __m256i, hv);
                    if _mm256_testz_si256(a_cur, a_cur) == 0 {
                        let lo = _mm256_srai_epi32(
                            _mm256_madd_epi16(_mm256_unpacklo_epi16(hv_prev, hv), v_fy_pair),
                            12,
                        );
                        let hi = _mm256_srai_epi32(
                            _mm256_madd_epi16(_mm256_unpackhi_epi16(hv_prev, hv), v_fy_pair),
                            12,
                        );
                        let v = _mm256_packus_epi32(lo, hi);
                        let shade =
                            _mm256_cvtepu8_epi16(_mm_loadu_si128(out_ptr.add(j) as *const __m128i));
                        let inv_v = _mm256_sub_epi16(v_255, v);
                        let dark = _mm256_srli_epi16(_mm256_mullo_epi16(inv_v, shade), 8);
                        let dark = _mm256_min_epi16(_mm256_max_epi16(dark, v_64), shade);
                        let zero_mask = _mm256_cmpeq_epi16(a_cur, v_zero);
                        let res = _mm256_blendv_epi8(dark, shade, zero_mask);
                        let packed = _mm256_packus_epi16(res, res);
                        let ordered = _mm256_permute4x64_epi64(packed, 0b11_01_10_00);
                        _mm_storeu_si128(
                            out_ptr.add(j) as *mut __m128i,
                            _mm256_castsi256_si128(ordered),
                        );
                    }
                }
                j += 16;
            }
            if j + 8 <= win.visible {
                unsafe {
                    let src_cur = _mm_cvtepu8_epi16(_mm_loadl_epi64(
                        src_row.add(win.c0 + j) as *const __m128i
                    ));
                    let src_left = _mm_cvtepu8_epi16(_mm_loadl_epi64(
                        src_row.add(win.c0 + j - 1) as *const __m128i
                    ));
                    let a_cur = _mm_mulhi_epu16(src_cur, s_int);
                    let a_left = _mm_mulhi_epu16(src_left, s_int);
                    let hv = _mm_add_epi16(
                        _mm_mullo_epi16(a_cur, s_fx),
                        _mm_mullo_epi16(a_left, s_inv_fx),
                    );
                    let hv_prev = _mm_loadu_si128(hv_ptr.add(j) as *const __m128i);
                    _mm_storeu_si128(hv_ptr.add(j) as *mut __m128i, hv);
                    if _mm_testz_si128(a_cur, a_cur) == 0 {
                        let lo = _mm_srai_epi32(
                            _mm_madd_epi16(_mm_unpacklo_epi16(hv_prev, hv), s_fy_pair),
                            12,
                        );
                        let hi = _mm_srai_epi32(
                            _mm_madd_epi16(_mm_unpackhi_epi16(hv_prev, hv), s_fy_pair),
                            12,
                        );
                        let v = _mm_packus_epi32(lo, hi);
                        let shade =
                            _mm_cvtepu8_epi16(_mm_loadl_epi64(out_ptr.add(j) as *const __m128i));
                        let inv_v = _mm_sub_epi16(s_255, v);
                        let dark = _mm_srli_epi16(_mm_mullo_epi16(inv_v, shade), 8);
                        let dark = _mm_min_epi16(_mm_max_epi16(dark, s_64), shade);
                        let zero_mask = _mm_cmpeq_epi16(a_cur, s_zero);
                        let res = _mm_blendv_epi8(dark, shade, zero_mask);
                        let packed = _mm_packus_epi16(res, res);
                        _mm_storel_epi64(out_ptr.add(j) as *mut __m128i, packed);
                    }
                }
                j += 8;
            }
            while j < win.visible {
                unsafe {
                    let a_cur = (i32::from(*src_row.add(win.c0 + j)) * win.intensity) >> 16;
                    let a_left = (i32::from(*src_row.add(win.c0 + j - 1)) * win.intensity) >> 16;
                    let hv = win.fx * a_cur + inv_fx * a_left;
                    let hv_prev = i32::from(*hv_ptr.add(j));
                    *hv_ptr.add(j) = hv as i16;
                    if a_cur != 0 {
                        let v = (inv_fy * hv_prev + win.fy * hv) >> 12;
                        let d = out_ptr.add(j);
                        let shade = i32::from(*d);
                        *d = (((255 - v) * shade) >> 8).max(DARKEN_FLOOR).min(shade) as u8;
                    }
                }
                j += 1;
            }
        }
    }
}
