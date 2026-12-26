use mandrake_tag::Rect;
use mandrake_tag::font::Bitmap32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlitBlend {
    OpaqueDest,
    StraightAlpha,
}

struct BlitSpan {
    src_x: usize,
    dst_x: usize,
    width: usize,
    src_y0: usize,
    src_y1: usize,
    dst_y0: usize,
    src_stride: usize,
    dst_stride: usize,
}

fn blit_span(canvas: &Bitmap32, at: Rect, src: &Bitmap32) -> Option<BlitSpan> {
    if src.width <= 0 || src.height <= 0 || canvas.width <= 0 || canvas.height <= 0 {
        return None;
    }
    let src_stride = src.width as usize;
    let dst_stride = canvas.width as usize;
    let src_len = src_stride.checked_mul(src.height as usize)?;
    let dst_len = dst_stride.checked_mul(canvas.height as usize)?;
    if src.pixels.len() < src_len || canvas.pixels.len() < dst_len {
        return None;
    }
    let left = i64::from(at.left);
    let top = i64::from(at.top);
    let sw = i64::from(src.width);
    let sh = i64::from(src.height);
    let dw = i64::from(canvas.width);
    let dh = i64::from(canvas.height);

    let x0 = left.max(0);
    let x1 = (left + sw).min(dw);
    if x1 <= x0 {
        return None;
    }
    let y0 = (-top).max(0);
    let y1 = sh.min(dh - top);
    if y1 <= y0 {
        return None;
    }
    Some(BlitSpan {
        src_x: (x0 - left) as usize,
        dst_x: x0 as usize,
        width: (x1 - x0) as usize,
        src_y0: y0 as usize,
        src_y1: y1 as usize,
        dst_y0: (y0 + top) as usize,
        src_stride,
        dst_stride,
    })
}

pub(crate) fn blit(canvas: &mut Bitmap32, at: Rect, src: &Bitmap32) {
    let Some(span) = blit_span(canvas, at, src) else {
        return;
    };
    for (row_offset, y) in (span.src_y0..span.src_y1).enumerate() {
        let cy = span.dst_y0 + row_offset;
        let from = y * span.src_stride + span.src_x;
        let to = cy * span.dst_stride + span.dst_x;
        canvas.pixels[to..to + span.width].copy_from_slice(&src.pixels[from..from + span.width]);
    }
}

pub(crate) fn blit_blended(
    canvas: &mut Bitmap32,
    at: Rect,
    src: &Bitmap32,
    opacity: u8,
    blend: BlitBlend,
) {
    if opacity == 0 {
        return;
    }
    let Some(span) = blit_span(canvas, at, src) else {
        return;
    };
    let op = u32::from(opacity);
    for (row_offset, y) in (span.src_y0..span.src_y1).enumerate() {
        let cy = span.dst_y0 + row_offset;
        let from = y * span.src_stride + span.src_x;
        let to = cy * span.dst_stride + span.dst_x;
        let dst_row = &mut canvas.pixels[to..to + span.width];
        let src_row = &src.pixels[from..from + span.width];
        for (dst, &px) in dst_row.iter_mut().zip(src_row) {
            let pa = px >> 24;
            if pa == 0 {
                continue;
            }
            let sa = if op == 255 { pa } else { (pa * op + 127) / 255 };
            if sa == 0 {
                continue;
            }
            match blend {
                BlitBlend::OpaqueDest => {
                    if sa == 0xff {
                        *dst = px;
                    } else {
                        let inv = 255 - sa;
                        let dr = (*dst >> 16) & 0xff;
                        let dg = (*dst >> 8) & 0xff;
                        let db = *dst & 0xff;
                        let sr = (px >> 16) & 0xff;
                        let sg = (px >> 8) & 0xff;
                        let sb = px & 0xff;
                        let r = (sr * sa + dr * inv + 127) / 255;
                        let g = (sg * sa + dg * inv + 127) / 255;
                        let b = (sb * sa + db * inv + 127) / 255;
                        *dst = 0xff00_0000 | (r << 16) | (g << 8) | b;
                    }
                }
                BlitBlend::StraightAlpha => {
                    let da = *dst >> 24;
                    if sa == 255 || da == 0 {
                        *dst = (sa << 24) | (px & 0x00ff_ffff);
                    } else if da == 255 {
                        let inv = 255 - sa;
                        let dr = (*dst >> 16) & 0xff;
                        let dg = (*dst >> 8) & 0xff;
                        let db = *dst & 0xff;
                        let sr = (px >> 16) & 0xff;
                        let sg = (px >> 8) & 0xff;
                        let sb = px & 0xff;
                        let r = (sr * sa + dr * inv + 127) / 255;
                        let g = (sg * sa + dg * inv + 127) / 255;
                        let b = (sb * sa + db * inv + 127) / 255;
                        *dst = 0xff00_0000 | (r << 16) | (g << 8) | b;
                    } else {
                        let inv = 255 - sa;
                        let da_inv = da * inv;
                        let out_a = (sa + (da_inv + 127) / 255).min(255);
                        let denom = out_a * 255;
                        let half = denom / 2;
                        let dr = (*dst >> 16) & 0xff;
                        let dg = (*dst >> 8) & 0xff;
                        let db = *dst & 0xff;
                        let sr = (px >> 16) & 0xff;
                        let sg = (px >> 8) & 0xff;
                        let sb = px & 0xff;
                        let r = ((sr * sa * 255 + dr * da_inv + half) / denom).min(255);
                        let g = ((sg * sa * 255 + dg * da_inv + half) / denom).min(255);
                        let b = ((sb * sa * 255 + db * da_inv + half) / denom).min(255);
                        *dst = (out_a << 24) | (r << 16) | (g << 8) | b;
                    }
                }
            }
        }
    }
}

pub(crate) fn blit_alpha_opacity(canvas: &mut Bitmap32, at: Rect, src: &Bitmap32, opacity: u8) {
    blit_blended(canvas, at, src, opacity, BlitBlend::OpaqueDest);
}

#[cfg(test)]
pub(crate) fn blit_straight_alpha_opacity(
    canvas: &mut Bitmap32,
    at: Rect,
    src: &Bitmap32,
    opacity: u8,
) {
    blit_blended(canvas, at, src, opacity, BlitBlend::StraightAlpha);
}
