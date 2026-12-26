use super::{frame_cell_size, frame_level_offsets, sprite_mip_sizes};

#[derive(Clone, Copy)]
pub(super) struct MipRectRef<'a> {
    pub data: &'a [u8],
    pub row_stride: usize,
    pub x_bytes: usize,
    pub width: u32,
    pub height: u32,
}

pub(super) struct MipRectMut<'a> {
    pub data: &'a mut [u8],
    pub row_stride: usize,
    pub x_bytes: usize,
    pub width: u32,
    pub height: u32,
}

#[inline]
fn mip_axis(i: u32, dn: u32, sn: u32) -> (usize, usize, f32) {
    let s = ((i as f32 + 0.5) * sn as f32 / dn as f32 - 0.5).clamp(0.0, (sn - 1) as f32);
    let i0 = s.floor() as u32;
    (i0 as usize, (i0 + 1).min(sn - 1) as usize, s - i0 as f32)
}

pub(super) fn downsample_rect_into(
    src: MipRectRef<'_>,
    dst: MipRectMut<'_>,
    col_scratch: &mut Vec<(usize, usize, f32)>,
) {
    if src.width == dst.width.saturating_mul(2) && src.height == dst.height.saturating_mul(2) {
        let src_width_bytes = src.width as usize * 4;
        let dst_width_bytes = dst.width as usize * 4;
        for y in 0..dst.height as usize {
            let r0 = &src.data[(y * 2) * src.row_stride + src.x_bytes..][..src_width_bytes];
            let r1 = &src.data[(y * 2 + 1) * src.row_stride + src.x_bytes..][..src_width_bytes];
            let out_row = &mut dst.data[y * dst.row_stride + dst.x_bytes..][..dst_width_bytes];
            for (px, (top_pair, bot_pair)) in out_row.as_chunks_mut::<4>().0.iter_mut().zip(
                r0.as_chunks::<8>()
                    .0
                    .iter()
                    .zip(r1.as_chunks::<8>().0.iter()),
            ) {
                for ch in 0..4 {
                    let sum = u16::from(top_pair[ch])
                        + u16::from(top_pair[ch + 4])
                        + u16::from(bot_pair[ch])
                        + u16::from(bot_pair[ch + 4])
                        + 2;
                    px[ch] = (sum >> 2) as u8;
                }
            }
        }
        return;
    }
    downsample_rect_general_into(src, dst, col_scratch);
}

pub(super) fn downsample_rect_general_into(
    src: MipRectRef<'_>,
    dst: MipRectMut<'_>,
    col_scratch: &mut Vec<(usize, usize, f32)>,
) {
    col_scratch.clear();
    col_scratch.extend((0..dst.width).map(|x| mip_axis(x, dst.width, src.width)));
    let src_width_bytes = src.width as usize * 4;
    let dst_width_bytes = dst.width as usize * 4;
    for y in 0..dst.height {
        let (y0, y1, fy) = mip_axis(y, dst.height, src.height);
        let r0 = &src.data[y0 * src.row_stride + src.x_bytes..][..src_width_bytes];
        let r1 = &src.data[y1 * src.row_stride + src.x_bytes..][..src_width_bytes];
        let out_row = &mut dst.data[y as usize * dst.row_stride + dst.x_bytes..][..dst_width_bytes];
        for (px, &(x0, x1, fx)) in out_row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(col_scratch.iter())
        {
            for ch in 0..4 {
                let (a, b) = (r0[x0 * 4 + ch] as f32, r0[x1 * 4 + ch] as f32);
                let (c, d) = (r1[x0 * 4 + ch] as f32, r1[x1 * 4 + ch] as f32);
                let top = a + (b - a) * fx;
                let bottom = c + (d - c) * fx;
                px[ch] = (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

pub(super) fn atlas_cell_image(img: &image::RgbaImage) -> image::RgbaImage {
    let (w, h) = (img.width().max(1), img.height().max(1));
    let (cw, ch) = frame_cell_size(w, h);
    let mut cell = image::RgbaImage::new(cw, ch);
    for (level, &(ox, oy)) in sprite_mip_chain(img)
        .iter()
        .zip(frame_level_offsets(w, h).iter())
    {
        image::imageops::replace(&mut cell, level, (ox + 1).into(), (oy + 1).into());
    }
    cell
}

fn blit_rgba_clipped(
    page: &mut [u8],
    page_w: u32,
    page_h: u32,
    px: u32,
    rel_py: u32,
    src: &image::RgbaImage,
) {
    if px >= page_w || rel_py >= page_h {
        return;
    }
    let copy_w = src.width().min(page_w - px) as usize;
    let copy_h = src.height().min(page_h - rel_py) as usize;
    if copy_w == 0 || copy_h == 0 {
        return;
    }
    let page_row = page_w as usize * 4;
    let src_row = src.width() as usize * 4;
    let copy_bytes = copy_w * 4;
    let dst_x_bytes = px as usize * 4;
    let raw = src.as_raw();
    for y in 0..copy_h {
        let dst_start = (rel_py as usize + y) * page_row + dst_x_bytes;
        let src_start = y * src_row;
        page[dst_start..dst_start + copy_bytes]
            .copy_from_slice(&raw[src_start..src_start + copy_bytes]);
    }
}

pub(super) fn blit_atlas_cell_into_page(
    page: &mut [u8],
    page_w: u32,
    page_y_offset: u32,
    px: u32,
    py: u32,
    img: &image::RgbaImage,
    col_scratch: &mut Vec<(usize, usize, f32)>,
) {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || page_w == 0 {
        return;
    }
    let page_row = page_w as usize * 4;
    let page_h = (page.len() / page_row) as u32;
    let (cw, ch) = frame_cell_size(w, h);
    let Some(rel_py) = py.checked_sub(page_y_offset) else {
        return;
    };
    if px.saturating_add(cw) > page_w || rel_py.saturating_add(ch) > page_h {
        let cell = atlas_cell_image(img);
        blit_rgba_clipped(page, page_w, page_h, px, rel_py, &cell);
        return;
    }

    let dst0_x_bytes = (px + 1) as usize * 4;
    let dst0_y = (rel_py + 1) as usize;
    let src_row = w as usize * 4;
    let raw = img.as_raw();
    for y in 0..h as usize {
        let dst_start = (dst0_y + y) * page_row + dst0_x_bytes;
        let src_start = y * src_row;
        page[dst_start..dst_start + src_row].copy_from_slice(&raw[src_start..src_start + src_row]);
    }

    if w == 1 && h == 1 {
        return;
    }

    let mip_x_bytes = (px + w + 2) as usize * 4;
    let mut prev_w = w;
    let mut prev_h = h;
    let mut prev_y_in_page = 0usize;
    let mut cur_oy = 0u32;
    let mut level_idx = 1usize;

    loop {
        let dw = (prev_w >> 1).max(1);
        let dh = (prev_h >> 1).max(1);
        let dst_y = (rel_py + cur_oy + 1) as usize;

        if level_idx == 1 {
            let dst_slice = &mut page[dst_y * page_row..];
            downsample_rect_into(
                MipRectRef {
                    data: raw,
                    row_stride: src_row,
                    x_bytes: 0,
                    width: prev_w,
                    height: prev_h,
                },
                MipRectMut {
                    data: dst_slice,
                    row_stride: page_row,
                    x_bytes: mip_x_bytes,
                    width: dw,
                    height: dh,
                },
                col_scratch,
            );
        } else {
            let (upper, lower) = page.split_at_mut(dst_y * page_row);
            let src_slice = &upper[prev_y_in_page * page_row..];
            downsample_rect_into(
                MipRectRef {
                    data: src_slice,
                    row_stride: page_row,
                    x_bytes: mip_x_bytes,
                    width: prev_w,
                    height: prev_h,
                },
                MipRectMut {
                    data: lower,
                    row_stride: page_row,
                    x_bytes: mip_x_bytes,
                    width: dw,
                    height: dh,
                },
                col_scratch,
            );
        }

        prev_w = dw;
        prev_h = dh;
        prev_y_in_page = dst_y;
        cur_oy += dh + 1;
        level_idx += 1;
        if dw == 1 && dh == 1 {
            break;
        }
    }
}

pub fn downsample_mip_level(src: &image::RgbaImage, w: u32, h: u32) -> image::RgbaImage {
    let (sw, sh) = (src.width().max(1), src.height().max(1));
    let (dw, dh) = (w.max(1), h.max(1));
    let mut dst = image::RgbaImage::new(dw, dh);
    let mut col_scratch = Vec::with_capacity(dw as usize);
    downsample_rect_into(
        MipRectRef {
            data: src.as_raw(),
            row_stride: sw as usize * 4,
            x_bytes: 0,
            width: sw,
            height: sh,
        },
        MipRectMut {
            data: dst.as_mut(),
            row_stride: dw as usize * 4,
            x_bytes: 0,
            width: dw,
            height: dh,
        },
        &mut col_scratch,
    );
    dst
}

pub fn sprite_mip_chain(img: &image::RgbaImage) -> Vec<image::RgbaImage> {
    let sizes = sprite_mip_sizes(img.width(), img.height());
    let mut chain = vec![img.clone()];
    for &(w, h) in &sizes[1..] {
        let next = downsample_mip_level(chain.last().unwrap(), w, h);
        chain.push(next);
    }
    chain
}
