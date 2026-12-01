use std::collections::HashMap;

use mandrake_tag::mesh::MeshTag;
use mandrake_view::landscape::PixelRect;

pub struct M3TerrainStainSurface {
    width: u32,
    height: u32,
    cell_width: u16,
    cell_height: u16,
    base_rgba: Vec<u8>,
    rgba: Vec<u8>,
    blood_accum: HashMap<(u32, u32), [u16; 4]>,
}

impl M3TerrainStainSurface {
    pub fn new(
        width: u32,
        height: u32,
        cell_width: u16,
        cell_height: u16,
        initial_rgba: Vec<u8>,
    ) -> Self {
        let rgba = initial_rgba.clone();
        Self {
            width,
            height,
            cell_width,
            cell_height,
            base_rgba: initial_rgba,
            rgba,
            blood_accum: HashMap::new(),
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    pub fn world_to_texel(&self, fixed_x: i32, fixed_y: i32) -> Option<(u32, u32)> {
        if self.width == 0 || self.height == 0 || self.cell_width == 0 || self.cell_height == 0 {
            return None;
        }
        let max_x = i64::from(self.cell_width) * 512;
        let max_y = i64::from(self.cell_height) * 512;
        if fixed_x < 0 || fixed_y < 0 || i64::from(fixed_x) >= max_x || i64::from(fixed_y) >= max_y
        {
            return None;
        }
        let tx = ((i64::from(fixed_x) * i64::from(self.width)) / max_x) as u32;
        let ty = ((i64::from(fixed_y) * i64::from(self.height)) / max_y) as u32;
        Some((tx.min(self.width - 1), ty.min(self.height - 1)))
    }

    fn is_submerged(mesh: &MeshTag, fixed_x: i32, fixed_y: i32) -> bool {
        let cx = fixed_x >> 9;
        let cy = fixed_y >> 9;
        if cx < 0 || cy < 0 || cx >= i32::from(mesh.cell_width) || cy >= i32::from(mesh.cell_height)
        {
            return true;
        }
        mesh.cell_at(cx as usize, cy as usize)
            .is_some_and(|c| (c.flags & 0x1800) != 0 && c.media_height >= c.physical_height)
    }

    fn composite_texel(&mut self, tx: u32, ty: u32) {
        let Some(idx) = (ty as usize)
            .checked_mul(self.width as usize)
            .and_then(|n| n.checked_add(tx as usize))
            .and_then(|n| n.checked_mul(4))
        else {
            return;
        };
        let Some(end) = idx.checked_add(4) else {
            return;
        };
        if end > self.rgba.len() || end > self.base_rgba.len() {
            return;
        }
        let base = [
            u32::from(self.base_rgba[idx]),
            u32::from(self.base_rgba[idx + 1]),
            u32::from(self.base_rgba[idx + 2]),
            u32::from(self.base_rgba[idx + 3]),
        ];
        if let Some(&acc) = self.blood_accum.get(&(tx, ty)) {
            let a = u32::from(acc[3]);
            if a < 0x100 {
                self.rgba[idx] = base[0] as u8;
                self.rgba[idx + 1] = base[1] as u8;
                self.rgba[idx + 2] = base[2] as u8;
            } else if a >= 0x4000 {
                for ch in 0..3 {
                    self.rgba[idx + ch] = ((u32::from(acc[ch]) * 255) / a).min(255) as u8;
                }
            } else {
                let inv_scale = (0x4100u32.saturating_sub(a)) >> 9;
                for ch in 0..3 {
                    let dst = (base[ch] * inv_scale) >> 5;
                    let src = u32::from(acc[ch]) >> 6;
                    self.rgba[idx + ch] = (dst + src).min(255) as u8;
                }
            }
            self.rgba[idx + 3] = base[3] as u8;
        } else {
            self.rgba[idx] = base[0] as u8;
            self.rgba[idx + 1] = base[1] as u8;
            self.rgba[idx + 2] = base[2] as u8;
            self.rgba[idx + 3] = base[3] as u8;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_blood_mark(
        &mut self,
        mesh: &MeshTag,
        fixed_x: i32,
        fixed_y: i32,
        r: u8,
        g: u8,
        b: u8,
        intensity: u8,
    ) -> Option<PixelRect> {
        if intensity == 0 || Self::is_submerged(mesh, fixed_x, fixed_y) {
            return None;
        }
        let (tx, ty) = self.world_to_texel(fixed_x, fixed_y)?;
        let inten = u32::from(intensity);
        let inv = 256u32.saturating_sub(inten);
        let entry = self.blood_accum.entry((tx, ty)).or_insert([0; 4]);
        let had_blood = (entry[0] | entry[1] | entry[2]) != 0;
        if had_blood {
            entry[0] =
                (((u32::from(entry[0]) * inv) >> 8) + u32::from(r) * inten).min(65535) as u16;
            entry[1] =
                (((u32::from(entry[1]) * inv) >> 8) + u32::from(g) * inten).min(65535) as u16;
            entry[2] =
                (((u32::from(entry[2]) * inv) >> 8) + u32::from(b) * inten).min(65535) as u16;
            entry[3] = (((u32::from(entry[3]) * inv) >> 8) + 255 * inten).min(65535) as u16;
        } else {
            entry[0] = (u32::from(r) * inten).min(65535) as u16;
            entry[1] = (u32::from(g) * inten).min(65535) as u16;
            entry[2] = (u32::from(b) * inten).min(65535) as u16;
            entry[3] = (255 * inten).min(65535) as u16;
        }
        self.composite_texel(tx, ty);
        Some(PixelRect {
            x: tx,
            y: ty,
            width: 1,
            height: 1,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_texture_stain(
        &mut self,
        mesh: &MeshTag,
        fixed_x: i32,
        fixed_y: i32,
        stain_w: u32,
        stain_h: u32,
        stain_rgba: &[u8],
        orientation: u8,
    ) -> Option<PixelRect> {
        if stain_w == 0 || stain_h == 0 || Self::is_submerged(mesh, fixed_x, fixed_y) {
            return None;
        }
        let stain_bytes = usize::try_from(stain_w)
            .ok()?
            .checked_mul(usize::try_from(stain_h).ok()?)?
            .checked_mul(4)?;
        if stain_rgba.len() < stain_bytes {
            return None;
        }
        let (cx, cy) = self.world_to_texel(fixed_x, fixed_y)?;
        let transpose = (orientation & 1) != 0;
        let flip_x = (orientation & 2) != 0;
        let flip_y = (orientation & 4) != 0;
        let (dst_w, dst_h) = if transpose {
            (i64::from(stain_h), i64::from(stain_w))
        } else {
            (i64::from(stain_w), i64::from(stain_h))
        };
        let x0 = i64::from(cx) - dst_w / 2;
        let y0 = i64::from(cy) - dst_h / 2;
        let clip_x0 = x0.max(0);
        let clip_y0 = y0.max(0);
        let clip_x1 = (x0 + dst_w).min(i64::from(self.width));
        let clip_y1 = (y0 + dst_h).min(i64::from(self.height));
        if clip_x0 >= clip_x1 || clip_y0 >= clip_y1 {
            return None;
        }

        let surface_w = self.width as usize;
        let stain_w_u = stain_w as usize;
        for dy in clip_y0..clip_y1 {
            let ly = dy - y0;
            for dx in clip_x0..clip_x1 {
                let lx = dx - x0;
                let (mut sx, mut sy) = if transpose { (ly, lx) } else { (lx, ly) };
                if flip_x {
                    sx = i64::from(stain_w) - 1 - sx;
                }
                if flip_y {
                    sy = i64::from(stain_h) - 1 - sy;
                }
                let sidx = ((sy as usize) * stain_w_u + (sx as usize)) * 4;
                let sa = u32::from(stain_rgba[sidx + 3]);
                if sa == 0 {
                    continue;
                }
                let inv = 255 - sa;
                let Some(didx) = (dy as usize)
                    .checked_mul(surface_w)
                    .and_then(|n| n.checked_add(dx as usize))
                    .and_then(|n| n.checked_mul(4))
                else {
                    continue;
                };
                if didx.checked_add(4).is_none_or(|e| e > self.base_rgba.len()) {
                    continue;
                }
                for ch in 0..3 {
                    let s = u32::from(stain_rgba[sidx + ch]);
                    let d = u32::from(self.base_rgba[didx + ch]);
                    self.base_rgba[didx + ch] = ((s * sa + d * inv + 127) / 255) as u8;
                }
                self.composite_texel(dx as u32, dy as u32);
            }
        }

        Some(PixelRect {
            x: clip_x0 as u32,
            y: clip_y0 as u32,
            width: (clip_x1 - clip_x0) as u32,
            height: (clip_y1 - clip_y0) as u32,
        })
    }

    pub fn region_rgba(&self, rect: PixelRect) -> Vec<u8> {
        if rect.x >= self.width || rect.y >= self.height || rect.width == 0 || rect.height == 0 {
            return Vec::new();
        }
        let max_w = self.width - rect.x;
        let max_h = self.height - rect.y;
        let w = rect.width.min(max_w);
        let h = rect.height.min(max_h);
        let Some(row_bytes) = usize::try_from(w).ok().and_then(|n| n.checked_mul(4)) else {
            return Vec::new();
        };
        let Some(total_bytes) = row_bytes.checked_mul(usize::try_from(h).ok().unwrap_or(0)) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(total_bytes.min(self.rgba.len()));
        let surface_w = self.width as usize;
        for row in rect.y..rect.y + h {
            let Some(start) = (row as usize)
                .checked_mul(surface_w)
                .and_then(|n| n.checked_add(rect.x as usize))
                .and_then(|n| n.checked_mul(4))
            else {
                break;
            };
            let Some(end) = start.checked_add(row_bytes) else {
                break;
            };
            let Some(slice) = self.rgba.get(start..end) else {
                break;
            };
            out.extend_from_slice(slice);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_tag::m3::M3MeshTag;
    use mandrake_tag::mesh::Myth2Cell;

    fn test_mesh(w: u16, h: u16) -> MeshTag {
        let mut raw = vec![0u8; M3MeshTag::HEADER_SIZE + 1024 * 32];
        raw[0x08..0x0a].copy_from_slice(&1u16.to_be_bytes());
        raw[0x0a..0x0c].copy_from_slice(&1u16.to_be_bytes());
        raw[0x18..0x1c].copy_from_slice(&(M3MeshTag::HEADER_SIZE as u32).to_be_bytes());
        raw[0x1c..0x20].copy_from_slice(&((1024 * 32) as u32).to_be_bytes());
        let mut mesh = M3MeshTag::from_bytes(&raw)
            .expect("valid minimal M3 mesh")
            .mesh;
        mesh.cell_width = w;
        mesh.cell_height = h;
        mesh.cells = vec![Myth2Cell::default(); usize::from(w) * usize::from(h)];
        mesh
    }

    #[test]
    fn world_to_texel_matches_landscape_uv() {
        let surface = M3TerrainStainSurface::new(64, 64, 8, 8, vec![0u8; 64 * 64 * 4]);
        assert_eq!(surface.world_to_texel(0, 0), Some((0, 0)));
        assert_eq!(
            surface.world_to_texel(8 * 512 - 1, 8 * 512 - 1),
            Some((63, 63))
        );
        assert_eq!(surface.world_to_texel(2 * 512, 3 * 512), Some((16, 24)));
        assert_eq!(surface.world_to_texel(-1, 0), None);
        assert_eq!(surface.world_to_texel(8 * 512, 0), None);
    }

    #[test]
    fn blood_mark_accumulates_crimson_on_snow_and_skips_water() {
        let mut mesh = test_mesh(8, 8);
        let white_snow = vec![240u8; 64 * 64 * 4];
        let mut surface = M3TerrainStainSurface::new(64, 64, 8, 8, white_snow);

        let rect1 = surface
            .apply_blood_mark(&mesh, 4 * 512 + 256, 3 * 512 + 256, 100, 5, 0, 30)
            .expect("blood mark on dry snow");
        assert_eq!(rect1.x, 36);
        assert_eq!(rect1.y, 28);
        assert_eq!(rect1.width, 1);
        assert_eq!(rect1.height, 1);
        let px1 = surface.region_rgba(rect1);
        assert!(
            px1[0] < 200 && px1[0] > px1[1] + 40 && px1[1] >= px1[2],
            "first blood drop should visibly redden snow: {px1:?}"
        );

        for _ in 0..4 {
            surface.apply_blood_mark(&mesh, 4 * 512 + 256, 3 * 512 + 256, 100, 5, 0, 30);
        }
        let px_heavy = surface.region_rgba(rect1);
        assert!(
            px_heavy[0] <= 110 && px_heavy[0] >= 90,
            "saturated blood should reach full crimson R: {px_heavy:?}"
        );
        assert!(px_heavy[1] <= 10);
        assert!(px_heavy[2] <= 5);

        mesh.cells[2 * 8 + 2].flags = 0x0800;
        mesh.cells[2 * 8 + 2].media_height = 100;
        mesh.cells[2 * 8 + 2].physical_height = 50;
        assert!(
            surface
                .apply_blood_mark(&mesh, 2 * 512 + 100, 2 * 512 + 100, 100, 5, 0, 30)
                .is_none()
        );
    }

    #[test]
    fn texture_stain_blends_and_clips_at_edges() {
        let mesh = test_mesh(8, 8);
        let white = vec![255u8; 64 * 64 * 4];
        let mut surface = M3TerrainStainSurface::new(64, 64, 8, 8, white);
        let stain = vec![
            120, 10, 10, 255, 20, 200, 20, 255, 120, 10, 10, 255, 20, 200, 20, 255,
        ];
        let rect = surface
            .apply_texture_stain(&mesh, 2 * 512, 2 * 512, 2, 2, &stain, 0)
            .expect("stain on dry cell");
        assert_eq!(rect.x, 15);
        assert_eq!(rect.width, 2);
        assert_eq!(rect.height, 2);
        let px = surface.region_rgba(rect);
        assert_eq!(&px[0..3], &[120, 10, 10]);
        assert_eq!(&px[4..7], &[20, 200, 20]);
    }

    #[test]
    fn terrain_stain_rejects_overflowing_and_oob_inputs() {
        let mesh = test_mesh(8, 8);
        let mut surface = M3TerrainStainSurface::new(8, 8, 8, 8, vec![255u8; 8 * 8 * 4]);
        assert!(
            surface
                .apply_texture_stain(&mesh, 512, 512, u32::MAX, u32::MAX, &[0u8; 16], 0)
                .is_none()
        );
        assert!(
            surface
                .apply_texture_stain(&mesh, 512, 512, 4, 4, &[0u8; 8], 0)
                .is_none()
        );
        assert!(
            surface
                .region_rgba(PixelRect {
                    x: 100,
                    y: 100,
                    width: 4,
                    height: 4,
                })
                .is_empty()
        );
        let clamped = surface.region_rgba(PixelRect {
            x: 6,
            y: 6,
            width: u32::MAX,
            height: u32::MAX,
        });
        assert_eq!(clamped.len(), 2 * 2 * 4);
    }
}
