use mandrake_tag::m3::TxstTag;
use mandrake_tag::mesh::MeshTag;

use super::lighting::M3GlobalLight;
use super::math::{vec3_dot, vec3_normalize};
use super::{MAX_M3_DETAIL_MASK_BYTES, MAX_M3_LANDSCAPE_BYTES, MAX_M3_SINGLE_TEX_BYTES};

pub fn build_m3_landscape_rgba(
    mesh: &MeshTag,
    txst: &TxstTag,
    light: Option<&M3GlobalLight>,
) -> Option<(u32, u32, Vec<u8>)> {
    let tiles_x = (usize::from(mesh.cell_width) / 32) * 2;
    let tiles_y = (usize::from(mesh.cell_height) / 32) * 2;
    let tile_count = tiles_x.checked_mul(tiles_y)?;
    if tiles_x == 0 || tiles_y == 0 || txst.stacks.len() < tile_count {
        return None;
    }
    let first = txst.stacks.first()?.textures.first()?;
    let tile_w = usize::from(first.width);
    let tile_h = usize::from(first.height);
    if tile_w == 0 || tile_h == 0 {
        return None;
    }

    let out_w = tiles_x.checked_mul(tile_w)?;
    let out_h = tiles_y.checked_mul(tile_h)?;
    let out_bytes = out_w.checked_mul(out_h)?.checked_mul(4)?;
    if out_bytes > MAX_M3_LANDSCAPE_BYTES {
        return None;
    }
    let out_w_u32 = u32::try_from(out_w).ok()?;
    let out_h_u32 = u32::try_from(out_h).ok()?;
    let mut rgba = vec![0u8; out_bytes];

    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            // Myth III stores terrain stacks right-to-left per row and horizontally flipped per tile.
            let stack_idx = ty * tiles_x + (tiles_x - 1 - tx);
            let Some(tex) = txst.stacks.get(stack_idx).and_then(|s| s.textures.first()) else {
                continue;
            };
            let Ok(tile_px) = tex.decode_rgba() else {
                continue;
            };
            let tex_w = usize::from(tex.width);
            let tex_h = usize::from(tex.height);
            let Some(expected_tile_bytes) = tex_w.checked_mul(tex_h).and_then(|n| n.checked_mul(4))
            else {
                continue;
            };
            if tile_px.len() < expected_tile_bytes {
                continue;
            }
            let tw = tex_w.min(tile_w);
            let th = tex_h.min(tile_h);
            for y in 0..th {
                let dst_y = ty * tile_h + y;
                let src_row = y * tex_w * 4;
                let dst_row = (dst_y * out_w + tx * tile_w) * 4;
                for x in 0..tw {
                    let src_px = src_row + x * 4;
                    let dst_px = dst_row + (tw - 1 - x) * 4;
                    rgba[dst_px..dst_px + 4].copy_from_slice(&tile_px[src_px..src_px + 4]);
                }
            }
        }
    }

    if let Some(glli) = light {
        let cw = usize::from(mesh.cell_width);
        let ch = usize::from(mesh.cell_height);
        let cell_count = cw.checked_mul(ch)?;
        let height_at = |cx: isize, cy: isize| -> f32 {
            let x = cx.clamp(0, cw as isize - 1) as usize;
            let y = cy.clamp(0, ch as isize - 1) as usize;
            mesh.cells
                .get(y * cw + x)
                .map_or(0.0, |c| f32::from(c.physical_height) / 512.0)
        };
        let sun_dir = vec3_normalize(glli.sun_dir);
        let fill_dir = vec3_normalize(glli.fill_dir);
        let mut cell_shade = vec![[1.0f32; 3]; cell_count];
        for cy in 0..ch {
            for cx in 0..cw {
                let hl = height_at(cx as isize - 1, cy as isize);
                let hr = height_at(cx as isize + 1, cy as isize);
                let hu = height_at(cx as isize, cy as isize - 1);
                let hd = height_at(cx as isize, cy as isize + 1);
                let normal = vec3_normalize([hr - hl, 2.0, hu - hd]);
                cell_shade[cy * cw + cx] =
                    glli.shade_unit_normal_with_dirs(normal, sun_dir, fill_dir);
            }
        }
        let texels_per_cell_x = (out_w as f32) / (cw as f32);
        let texels_per_cell_y = (out_h as f32) / (ch as f32);
        for py in 0..out_h {
            let fy = (py as f32 + 0.5) / texels_per_cell_y - 0.5;
            let y0 = (fy.floor() as isize).clamp(0, ch as isize - 1) as usize;
            let y1 = (y0 + 1).min(ch - 1);
            let ty = (fy - fy.floor()).clamp(0.0, 1.0);
            for px in 0..out_w {
                let fx = (px as f32 + 0.5) / texels_per_cell_x - 0.5;
                let x0 = (fx.floor() as isize).clamp(0, cw as isize - 1) as usize;
                let x1 = (x0 + 1).min(cw - 1);
                let tx = (fx - fx.floor()).clamp(0.0, 1.0);
                let s00 = cell_shade[y0 * cw + x0];
                let s10 = cell_shade[y0 * cw + x1];
                let s01 = cell_shade[y1 * cw + x0];
                let s11 = cell_shade[y1 * cw + x1];
                let idx = (py * out_w + px) * 4;
                for c in 0..3 {
                    let top = s00[c] * (1.0 - tx) + s10[c] * tx;
                    let bot = s01[c] * (1.0 - tx) + s11[c] * tx;
                    let s = top * (1.0 - ty) + bot * ty;
                    rgba[idx + c] =
                        ((f32::from(rgba[idx + c]) * s).round() as i32).clamp(0, 255) as u8;
                }
            }
        }
    }

    Some((out_w_u32, out_h_u32, rgba))
}

pub fn build_m3_terrain_lightmap_rgba(
    mesh: &MeshTag,
    light: &M3GlobalLight,
) -> (u32, u32, Vec<u8>) {
    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    let Some(rgba_len) = cw
        .checked_mul(ch)
        .and_then(|n| n.checked_mul(4))
        .filter(|&n| n > 0 && n <= MAX_M3_LANDSCAPE_BYTES)
    else {
        return (1, 1, vec![255, 255, 255, 255]);
    };
    let height_at = |cx: isize, cy: isize| -> f32 {
        let x = cx.clamp(0, cw as isize - 1) as usize;
        let y = cy.clamp(0, ch as isize - 1) as usize;
        mesh.cells
            .get(y * cw + x)
            .map_or(0.0, |c| f32::from(c.physical_height) / 512.0)
    };
    let sun_dir = vec3_normalize(light.sun_dir);
    let fill_dir = vec3_normalize(light.fill_dir);
    let mut rgba = vec![255u8; rgba_len];
    for cy in 0..ch {
        for cx in 0..cw {
            let hl = height_at(cx as isize - 1, cy as isize);
            let hr = height_at(cx as isize + 1, cy as isize);
            let hu = height_at(cx as isize, cy as isize - 1);
            let hd = height_at(cx as isize, cy as isize + 1);
            let n = vec3_normalize([hr - hl, 2.0, hu - hd]);
            let hemi = (0.5 + n[1] * 0.5).clamp(0.0, 1.0);
            let ndl1 = vec3_dot(n, sun_dir).max(0.0);
            let ndl2 = vec3_dot(n, fill_dir).max(0.0);
            let idx = (cy * cw + cx) * 4;
            for c in 0..3 {
                let s = (light.shadow_color[c]
                    + light.ambient_color[c] * hemi
                    + light.sun_color[c] * ndl1
                    + light.fill_color[c] * ndl2)
                    .clamp(0.0, 1.0);
                rgba[idx + c] = (s * 255.0).round() as u8;
            }
            rgba[idx + 3] = 255;
        }
    }
    (cw as u32, ch as u32, rgba)
}

pub const MAX_M3_DETAIL_LAYERS: usize = 16;

#[derive(Clone, Debug)]
pub struct M3DetailLayer {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub uv_basis: [f32; 4],
    pub uv_offset: [f32; 2],
}

#[derive(Clone, Debug)]
pub struct M3DetailMapData {
    pub cell_width: u32,
    pub cell_height: u32,
    pub mask_width: u32,
    pub mask_height: u32,
    pub layers: Vec<M3DetailLayer>,
    pub masks: Vec<Vec<u8>>,
}

pub fn m3_detail_uv_transform(metadata: [u32; 3]) -> ([f32; 4], [f32; 2]) {
    let off_u_i16 = (metadata[0] >> 16) as i16;
    let off_v_i16 = (metadata[0] & 0xffff) as i16;
    let ux_i16 = (metadata[1] >> 16) as i16;
    let uy_i16 = (metadata[1] & 0xffff) as i16;
    let vx_i16 = (metadata[2] >> 16) as i16;
    let vy_i16 = (metadata[2] & 0xffff) as i16;

    let off_u = f32::from(off_u_i16) / 1024.0;
    let off_v = f32::from(off_v_i16) / 1024.0;

    let (du_dx, du_dy) = if (ux_i16 | uy_i16) == 0 {
        (0.25, 0.0)
    } else {
        let ax = f32::from(ux_i16) / 1024.0;
        let ay = f32::from(uy_i16) / 1024.0;
        let inv = 1.0 / (ax * ax + ay * ay);
        (ax * inv, ay * inv)
    };

    let (dv_dx, dv_dy) = if (vx_i16 | vy_i16) == 0 {
        (0.0, 0.25)
    } else {
        let bx = f32::from(vx_i16) / 1024.0;
        let by = f32::from(vy_i16) / 1024.0;
        let inv = 1.0 / (bx * bx + by * by);
        (bx * inv, by * inv)
    };

    ([du_dx, du_dy, dv_dx, dv_dy], [off_u, off_v])
}

pub fn build_m3_detail_map(
    mesh: &MeshTag,
    terrain_txst: &TxstTag,
    detail_txst: &TxstTag,
) -> Option<M3DetailMapData> {
    let tiles_x = (usize::from(mesh.cell_width) / 32) * 2;
    let tiles_y = (usize::from(mesh.cell_height) / 32) * 2;
    let tile_count = tiles_x.checked_mul(tiles_y)?;
    if tiles_x == 0 || tiles_y == 0 || terrain_txst.stacks.len() < tile_count {
        return None;
    }

    let mut layers = Vec::new();
    for stack in &detail_txst.stacks {
        for tex in &stack.textures {
            if layers.len() >= MAX_M3_DETAIL_LAYERS {
                break;
            }
            if (tex.format.to_raw() >> 8) != 3 {
                continue;
            }
            let Ok(rgba) = tex.decode_rgba() else {
                continue;
            };
            if tex.width == 0 || tex.height == 0 {
                continue;
            }
            let (uv_basis, uv_offset) = m3_detail_uv_transform(tex.metadata);
            layers.push(M3DetailLayer {
                width: u32::from(tex.width),
                height: u32::from(tex.height),
                rgba,
                uv_basis,
                uv_offset,
            });
        }
    }
    if layers.is_empty() {
        return None;
    }

    let mut raw_mask_w = 0usize;
    let mut raw_mask_h = 0usize;
    'find_mask: for stack in terrain_txst.stacks.iter().take(tiles_x * tiles_y) {
        for tex in &stack.textures {
            if (tex.flags >> 8) == 1 && tex.width > 0 && tex.height > 0 {
                raw_mask_w = usize::from(tex.width);
                raw_mask_h = usize::from(tex.height);
                break 'find_mask;
            }
        }
    }
    if raw_mask_w == 0 || raw_mask_h == 0 {
        return None;
    }

    // Each subsection mask carries a 1-texel border for bilinear clamping; strip it when stitching.
    let border = usize::from(raw_mask_w >= 4 && raw_mask_h >= 4);
    let inner_w = raw_mask_w - 2 * border;
    let inner_h = raw_mask_h - 2 * border;
    let mask_width = tiles_x.checked_mul(inner_w)?;
    let mask_height = tiles_y.checked_mul(inner_h)?;
    let mask_pixels = mask_width.checked_mul(mask_height)?;
    let total_mask_bytes = mask_pixels.checked_mul(layers.len())?;
    if total_mask_bytes > MAX_M3_DETAIL_MASK_BYTES {
        return None;
    }
    let mask_width_u32 = u32::try_from(mask_width).ok()?;
    let mask_height_u32 = u32::try_from(mask_height).ok()?;
    let mut masks = vec![vec![0u8; mask_pixels]; layers.len()];
    let mut any_mask = false;

    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            let stack_idx = ty * tiles_x + (tiles_x - 1 - tx);
            let Some(stack) = terrain_txst.stacks.get(stack_idx) else {
                continue;
            };
            for tex in &stack.textures {
                if (tex.flags >> 8) != 1 {
                    continue;
                }
                let layer_idx = usize::from(tex.flags & 0xff);
                if layer_idx >= layers.len() {
                    continue;
                }
                let Ok(luma) = tex.decode_luma() else {
                    continue;
                };
                let tw = usize::from(tex.width);
                let th = usize::from(tex.height);
                let Some(tex_pixels) = tw.checked_mul(th) else {
                    continue;
                };
                if tw < raw_mask_w || th < raw_mask_h || luma.len() < tex_pixels {
                    continue;
                }
                let dst = &mut masks[layer_idx];
                for y in 0..inner_h {
                    let sy = y + border;
                    let dy = ty * inner_h + y;
                    let dst_row = dy * mask_width + tx * inner_w;
                    let src_row = sy * tw + border;
                    for x in 0..inner_w {
                        dst[dst_row + (inner_w - 1 - x)] = luma[src_row + x];
                    }
                }
                any_mask = true;
            }
        }
    }

    if !any_mask {
        return None;
    }

    Some(M3DetailMapData {
        cell_width: u32::from(mesh.cell_width),
        cell_height: u32::from(mesh.cell_height),
        mask_width: mask_width_u32,
        mask_height: mask_height_u32,
        layers,
        masks,
    })
}

pub fn apply_m3_team_colors(
    txst: &TxstTag,
    primary: Option<[u8; 3]>,
    secondary: Option<[u8; 3]>,
    rgba: &mut [u8],
    width: u32,
    height: u32,
) {
    let Some(stack) = txst.stacks.first() else {
        return;
    };
    let Some(pixel_count) = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
    else {
        return;
    };
    let Some(rgba_len) = pixel_count.checked_mul(4) else {
        return;
    };
    if rgba.len() < rgba_len {
        return;
    }
    let slots = [(0x0300u16, primary), (0x0301u16, secondary)];
    for (flag, color_opt) in slots {
        let Some(team_rgb) = color_opt else {
            continue;
        };
        let Some(mask_tex) = stack.textures.iter().find(|t| t.flags == flag) else {
            continue;
        };
        if u32::from(mask_tex.width) != width || u32::from(mask_tex.height) != height {
            continue;
        }
        let Ok(mask_luma) = mask_tex.decode_luma() else {
            continue;
        };
        if mask_luma.len() < pixel_count {
            continue;
        }
        let tr = f32::from(team_rgb[0]);
        let tg = f32::from(team_rgb[1]);
        let tb = f32::from(team_rgb[2]);
        for (px, &ml) in rgba[..rgba_len]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&mask_luma[..pixel_count])
        {
            let m = f32::from(ml) / 255.0;
            if m <= 0.01 {
                continue;
            }
            // Team-color areas store shading in the green channel of the diffuse texture.
            let shade = (f32::from(px[1]) / 255.0) * 1.45;
            let nr = (tr * shade).min(255.0);
            let ng = (tg * shade).min(255.0);
            let nb = (tb * shade).min(255.0);
            px[0] = (f32::from(px[0]) * (1.0 - m) + nr * m).round() as u8;
            px[1] = (f32::from(px[1]) * (1.0 - m) + ng * m).round() as u8;
            px[2] = (f32::from(px[2]) * (1.0 - m) + nb * m).round() as u8;
        }
    }
}

pub fn decode_m3_shadow_blob(
    txst: &TxstTag,
    shadow_color: [f32; 3],
) -> Option<(u32, u32, Vec<u8>)> {
    let tex = txst.stacks.first()?.textures.first()?;
    let w = usize::from(tex.width);
    let h = usize::from(tex.height);
    let pixel_count = w.checked_mul(h)?;
    let rgba_len = pixel_count.checked_mul(4)?;
    if w == 0 || h == 0 || rgba_len > MAX_M3_SINGLE_TEX_BYTES {
        return None;
    }
    let luma = tex.decode_luma().ok()?;
    if luma.len() < pixel_count {
        return None;
    }
    let r = (shadow_color[0].clamp(0.0, 1.0) * 60.0).round() as u8;
    let g = (shadow_color[1].clamp(0.0, 1.0) * 60.0).round() as u8;
    let b = (shadow_color[2].clamp(0.0, 1.0) * 60.0).round() as u8;
    let mut out = Vec::with_capacity(rgba_len);
    for &a in &luma[..pixel_count] {
        out.extend_from_slice(&[r, g, b, a]);
    }
    Some((u32::from(tex.width), u32::from(tex.height), out))
}
