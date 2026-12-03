use std::collections::{HashMap, VecDeque};

use mandrake_tag::mesh::MeshTag;
use mandrake_view::landscape::PixelRect;

pub const FOOTPRINT_TERRAIN_MASK: u32 = (1 << 7) | (1 << 9) | (1 << 10);
pub const STAIN_DIRTY_TILE_SIZE: u32 = 64;
const SNOW_WEATHER_GROUND_MASK: u32 = (1 << 5) | (1 << 6);
const MAX_FOOTPRINT_DEPTH: u8 = 116;
const MAX_FOOTPRINT_TEXELS: usize = 16_384;
const FOOTPRINT_FADE_START_TICKS: u32 = 1800;
const FOOTPRINT_FADE_INTERVAL_TICKS: u32 = 150;
const FOOTPRINT_FADE_STEP: u8 = 16;
const MAX_FADE_CHECKS_PER_TICK: usize = 32;

#[derive(Clone, Copy, Debug)]
struct FootprintTexel {
    depth: u8,
    last_tick: u32,
}

pub struct M3TerrainStainSurface {
    width: u32,
    height: u32,
    cell_width: u16,
    cell_height: u16,
    base_rgba: Vec<u8>,
    rgba: Vec<u8>,
    blood_accum: HashMap<(u32, u32), [u16; 4]>,
    footprint_accum: HashMap<(u32, u32), FootprintTexel>,
    footprint_order: VecDeque<(u32, u32)>,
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
            footprint_accum: HashMap::new(),
            footprint_order: VecDeque::new(),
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

    pub fn terrain_type_at(mesh: &MeshTag, fixed_x: i32, fixed_y: i32) -> Option<u8> {
        let cx = fixed_x >> 9;
        let cy = fixed_y >> 9;
        if cx < 0 || cy < 0 || cx >= i32::from(mesh.cell_width) || cy >= i32::from(mesh.cell_height)
        {
            return None;
        }
        let cell = mesh.cell_at(cx as usize, cy as usize)?;
        let fx = fixed_x & 0x1ff;
        let fy = fixed_y & 0x1ff;
        let tri = if ((cx ^ cy) & 1) != 0 {
            if fy < 0x200 - fx { 2 } else { 3 }
        } else if fy > fx {
            0
        } else {
            1
        };
        Some(if (tri & 1) != 0 {
            (cell.flags & 0xf) as u8
        } else {
            ((cell.flags >> 4) & 0xf) as u8
        })
    }

    pub fn terrain_accepts_footprints(mesh: &MeshTag, fixed_x: i32, fixed_y: i32) -> bool {
        Self::terrain_type_at(mesh, fixed_x, fixed_y)
            .is_some_and(|t| ((1u32 << t) & FOOTPRINT_TERRAIN_MASK) != 0)
    }

    pub fn footprint_count(&self) -> usize {
        self.footprint_accum.len()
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
        let mut base = [
            u32::from(self.base_rgba[idx]),
            u32::from(self.base_rgba[idx + 1]),
            u32::from(self.base_rgba[idx + 2]),
            u32::from(self.base_rgba[idx + 3]),
        ];
        if let Some(fp) = self.footprint_accum.get(&(tx, ty))
            && fp.depth > 0
        {
            let keep = 255u32.saturating_sub(u32::from(fp.depth));
            for ch in base.iter_mut().take(3) {
                *ch = (*ch * keep + 127) / 255;
            }
        }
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

    fn texel_is_snow(&self, tx: u32, ty: u32) -> bool {
        let Some(idx) = (ty as usize)
            .checked_mul(self.width as usize)
            .and_then(|n| n.checked_add(tx as usize))
            .and_then(|n| n.checked_mul(4))
        else {
            return false;
        };
        let Some(px) = self.base_rgba.get(idx..idx + 3) else {
            return false;
        };
        let (r, g, b) = (px[0], px[1], px[2]);
        let min_c = r.min(g).min(b);
        let max_c = r.max(g).max(b);
        min_c >= 135 && max_c - min_c <= 50 && u16::from(b) + 12 >= u16::from(r)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_footprint(
        &mut self,
        mesh: &MeshTag,
        fixed_x: i32,
        fixed_y: i32,
        intensity: u8,
        tick: u32,
        snow_weather: bool,
        dirty_out: &mut Vec<PixelRect>,
    ) -> bool {
        if intensity == 0 || Self::is_submerged(mesh, fixed_x, fixed_y) {
            return false;
        }
        let Some(terrain) = Self::terrain_type_at(mesh, fixed_x, fixed_y) else {
            return false;
        };
        let terrain_bit = 1u32 << terrain;
        let native_soft = (terrain_bit & FOOTPRINT_TERRAIN_MASK) != 0;
        let weather_ground = snow_weather && (terrain_bit & SNOW_WEATHER_GROUND_MASK) != 0;
        if !native_soft && !weather_ground {
            return false;
        }
        let Some((cx, cy)) = self.world_to_texel(fixed_x, fixed_y) else {
            return false;
        };
        if !native_soft && !self.texel_is_snow(cx, cy) {
            return false;
        }
        let texels_per_cell = if self.cell_width > 0 {
            (self.width / u32::from(self.cell_width)).max(1)
        } else {
            1
        };
        let stamp_size: u32 = if texels_per_cell >= 16 { 2 } else { 1 };
        let x1 = (cx + stamp_size).min(self.width);
        let y1 = (cy + stamp_size).min(self.height);
        let mut changed = false;

        for ty in cy..y1 {
            for tx in cx..x1 {
                let key = (tx, ty);
                let is_new = !self.footprint_accum.contains_key(&key);
                let entry = self.footprint_accum.entry(key).or_insert(FootprintTexel {
                    depth: 0,
                    last_tick: tick,
                });
                let next_depth = entry
                    .depth
                    .saturating_add(intensity)
                    .min(MAX_FOOTPRINT_DEPTH);
                entry.last_tick = tick;
                if is_new {
                    self.footprint_order.push_back(key);
                }
                if next_depth != entry.depth {
                    entry.depth = next_depth;
                    self.composite_texel(tx, ty);
                    changed = true;
                }
            }
        }

        if changed {
            dirty_out.push(PixelRect {
                x: cx,
                y: cy,
                width: x1 - cx,
                height: y1 - cy,
            });
        }

        while self.footprint_accum.len() > MAX_FOOTPRINT_TEXELS {
            let Some(oldest) = self.footprint_order.pop_front() else {
                break;
            };
            if self.footprint_accum.remove(&oldest).is_some() {
                self.composite_texel(oldest.0, oldest.1);
                dirty_out.push(PixelRect {
                    x: oldest.0,
                    y: oldest.1,
                    width: 1,
                    height: 1,
                });
            }
        }

        changed
    }

    pub fn fade_footprints(&mut self, current_tick: u32, dirty_out: &mut Vec<PixelRect>) {
        let mut checked = 0usize;
        while checked < MAX_FADE_CHECKS_PER_TICK {
            let Some(&key) = self.footprint_order.front() else {
                break;
            };
            let Some(&fp) = self.footprint_accum.get(&key) else {
                self.footprint_order.pop_front();
                continue;
            };
            if current_tick.saturating_sub(fp.last_tick) < FOOTPRINT_FADE_START_TICKS {
                break;
            }
            self.footprint_order.pop_front();
            checked += 1;
            let next_depth = fp.depth.saturating_sub(FOOTPRINT_FADE_STEP);
            if next_depth == 0 {
                self.footprint_accum.remove(&key);
            } else {
                let next_tick = current_tick
                    .saturating_sub(FOOTPRINT_FADE_START_TICKS)
                    .saturating_add(FOOTPRINT_FADE_INTERVAL_TICKS);
                self.footprint_accum.insert(
                    key,
                    FootprintTexel {
                        depth: next_depth,
                        last_tick: next_tick,
                    },
                );
                self.footprint_order.push_back(key);
            }
            self.composite_texel(key.0, key.1);
            dirty_out.push(PixelRect {
                x: key.0,
                y: key.1,
                width: 1,
                height: 1,
            });
        }
    }

    pub fn clear_footprints(&mut self, dirty_out: &mut Vec<PixelRect>) {
        if self.footprint_accum.is_empty() {
            return;
        }
        let keys: Vec<(u32, u32)> = self.footprint_accum.keys().copied().collect();
        self.footprint_accum.clear();
        self.footprint_order.clear();
        for (tx, ty) in keys {
            self.composite_texel(tx, ty);
            dirty_out.push(PixelRect {
                x: tx,
                y: ty,
                width: 1,
                height: 1,
            });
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

    pub fn region_rgba_into(&self, rect: PixelRect, out: &mut Vec<u8>) {
        out.clear();
        if rect.x >= self.width || rect.y >= self.height || rect.width == 0 || rect.height == 0 {
            return;
        }
        let max_w = self.width - rect.x;
        let max_h = self.height - rect.y;
        let w = rect.width.min(max_w);
        let h = rect.height.min(max_h);
        let Some(row_bytes) = usize::try_from(w).ok().and_then(|n| n.checked_mul(4)) else {
            return;
        };
        let Some(total_bytes) = row_bytes.checked_mul(usize::try_from(h).ok().unwrap_or(0)) else {
            return;
        };
        out.reserve(total_bytes.min(self.rgba.len()));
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
    }

    pub fn region_rgba(&self, rect: PixelRect) -> Vec<u8> {
        let mut out = Vec::new();
        self.region_rgba_into(rect, &mut out);
        out
    }
}

#[derive(Default)]
pub struct M3StainDirtyCoalescer {
    tile_bounds: HashMap<(u32, u32), (u32, u32, u32, u32)>,
    tile_keys: Vec<(u32, u32)>,
    coalesced: Vec<PixelRect>,
    staging_rgba: Vec<u8>,
}

impl M3StainDirtyCoalescer {
    pub fn coalesce(
        &mut self,
        dirty_rects: &[PixelRect],
        surface_w: u32,
        surface_h: u32,
    ) -> &[PixelRect] {
        self.coalesced.clear();
        if dirty_rects.is_empty() || surface_w == 0 || surface_h == 0 {
            return &self.coalesced;
        }
        if dirty_rects.len() == 1 {
            let r = dirty_rects[0];
            if r.x < surface_w && r.y < surface_h && r.width > 0 && r.height > 0 {
                let w = r.width.min(surface_w - r.x);
                let h = r.height.min(surface_h - r.y);
                self.coalesced.push(PixelRect {
                    x: r.x,
                    y: r.y,
                    width: w,
                    height: h,
                });
            }
            return &self.coalesced;
        }

        self.tile_bounds.clear();
        self.tile_keys.clear();

        for &rect in dirty_rects {
            if rect.x >= surface_w || rect.y >= surface_h || rect.width == 0 || rect.height == 0 {
                continue;
            }
            let rx0 = rect.x;
            let ry0 = rect.y;
            let rx1 = rect.x.saturating_add(rect.width).min(surface_w);
            let ry1 = rect.y.saturating_add(rect.height).min(surface_h);
            if rx0 >= rx1 || ry0 >= ry1 {
                continue;
            }

            let tx0 = rx0 / STAIN_DIRTY_TILE_SIZE;
            let tx1 = (rx1 - 1) / STAIN_DIRTY_TILE_SIZE;
            let ty0 = ry0 / STAIN_DIRTY_TILE_SIZE;
            let ty1 = (ry1 - 1) / STAIN_DIRTY_TILE_SIZE;

            for ty in ty0..=ty1 {
                let tile_y0 = ty * STAIN_DIRTY_TILE_SIZE;
                let tile_y1 = tile_y0.saturating_add(STAIN_DIRTY_TILE_SIZE).min(surface_h);
                let sub_y0 = ry0.max(tile_y0);
                let sub_y1 = ry1.min(tile_y1);
                for tx in tx0..=tx1 {
                    let tile_x0 = tx * STAIN_DIRTY_TILE_SIZE;
                    let tile_x1 = tile_x0.saturating_add(STAIN_DIRTY_TILE_SIZE).min(surface_w);
                    let sub_x0 = rx0.max(tile_x0);
                    let sub_x1 = rx1.min(tile_x1);
                    self.tile_bounds
                        .entry((ty, tx))
                        .and_modify(|b| {
                            b.0 = b.0.min(sub_x0);
                            b.1 = b.1.min(sub_y0);
                            b.2 = b.2.max(sub_x1);
                            b.3 = b.3.max(sub_y1);
                        })
                        .or_insert_with(|| {
                            self.tile_keys.push((ty, tx));
                            (sub_x0, sub_y0, sub_x1, sub_y1)
                        });
                }
            }
        }

        self.tile_keys.sort_unstable();
        for &key in &self.tile_keys {
            if let Some(&(x0, y0, x1, y1)) = self.tile_bounds.get(&key) {
                self.coalesced.push(PixelRect {
                    x: x0,
                    y: y0,
                    width: x1 - x0,
                    height: y1 - y0,
                });
            }
        }
        &self.coalesced
    }

    pub fn upload_dirty_rects(
        &mut self,
        surface: &M3TerrainStainSurface,
        dirty_rects: &[PixelRect],
        mut write_region: impl FnMut(PixelRect, &[u8]),
    ) {
        self.coalesce(dirty_rects, surface.width(), surface.height());
        for i in 0..self.coalesced.len() {
            let rect = self.coalesced[i];
            surface.region_rgba_into(rect, &mut self.staging_rgba);
            if !self.staging_rgba.is_empty() {
                write_region(rect, &self.staging_rgba);
            }
        }
    }

    #[cfg(test)]
    pub fn staging_capacity(&self) -> usize {
        self.staging_rgba.capacity()
    }
}

pub fn coalesce_stain_dirty_rects(
    dirty_rects: &[PixelRect],
    surface_w: u32,
    surface_h: u32,
    out: &mut Vec<PixelRect>,
) {
    let mut coalescer = M3StainDirtyCoalescer::default();
    out.clear();
    out.extend_from_slice(coalescer.coalesce(dirty_rects, surface_w, surface_h));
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

    #[test]
    fn footprints_darken_snow_and_mud_skip_grass_and_water_and_fade() {
        let mut mesh = test_mesh(8, 8);
        mesh.cells[3 * 8 + 3].flags = (7 << 4) | 7;
        mesh.cells[3 * 8 + 4].flags = (10 << 4) | 10;
        mesh.cells[3 * 8 + 5].flags = 0;
        mesh.cells[3 * 8 + 2].flags = 0x0800 | (7 << 4) | 7;
        mesh.cells[3 * 8 + 2].media_height = 100;
        mesh.cells[3 * 8 + 2].physical_height = 50;

        let snow = vec![240u8; 128 * 128 * 4];
        let mut surface = M3TerrainStainSurface::new(128, 128, 8, 8, snow);
        let mut dirty = Vec::new();

        assert!(!surface.apply_footprint(
            &mesh,
            5 * 512 + 256,
            3 * 512 + 256,
            56,
            10,
            false,
            &mut dirty
        ));
        assert!(!surface.apply_footprint(
            &mesh,
            2 * 512 + 256,
            3 * 512 + 256,
            56,
            10,
            true,
            &mut dirty
        ));
        assert!(dirty.is_empty());

        assert!(surface.apply_footprint(
            &mesh,
            3 * 512 + 256,
            3 * 512 + 256,
            56,
            10,
            false,
            &mut dirty
        ));
        assert!(surface.apply_footprint(
            &mesh,
            4 * 512 + 256,
            3 * 512 + 256,
            56,
            10,
            false,
            &mut dirty
        ));
        assert_eq!(dirty.len(), 2);
        assert_eq!(dirty[0].width, 2);
        assert_eq!(dirty[0].height, 2);
        let snow_px = surface.region_rgba(dirty[0]);
        assert!(
            snow_px[0] < 200 && snow_px[0] > 160,
            "snow footprint should darken visibly without turning black: {snow_px:?}"
        );

        for t in 11..20 {
            surface.apply_footprint(
                &mesh,
                3 * 512 + 256,
                3 * 512 + 256,
                56,
                t,
                false,
                &mut dirty,
            );
        }
        let clamped_px = surface.region_rgba(dirty[0]);
        assert!(
            clamped_px[0] >= 120,
            "repeated footprints must clamp at max depth: {clamped_px:?}"
        );

        dirty.clear();
        let mut tick = 20 + FOOTPRINT_FADE_START_TICKS;
        for _ in 0..10 {
            surface.fade_footprints(tick, &mut dirty);
            tick += FOOTPRINT_FADE_INTERVAL_TICKS;
        }
        assert_eq!(surface.footprint_count(), 0);
        let restored = surface.region_rgba(PixelRect {
            x: 56,
            y: 56,
            width: 1,
            height: 1,
        });
        assert_eq!(restored[0], 240);
    }

    #[test]
    fn tiled_dirty_coalescing_avoids_map_wide_union_and_reuses_staging_buffer() {
        let mut scattered = Vec::new();
        for i in 0..40u32 {
            let x = if i < 20 { 10 + (i % 5) } else { 3400 + (i % 5) };
            let y = if i < 20 {
                12 + (i / 5)
            } else {
                3800 + ((i - 20) / 5)
            };
            scattered.push(PixelRect {
                x,
                y,
                width: 1,
                height: 1,
            });
        }
        let mut out = Vec::new();
        coalesce_stain_dirty_rects(&scattered, 3584, 4096, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0],
            PixelRect {
                x: 10,
                y: 12,
                width: 5,
                height: 4,
            }
        );
        assert_eq!(
            out[1],
            PixelRect {
                x: 3400,
                y: 3800,
                width: 5,
                height: 4,
            }
        );
        let total_pixels: u64 = out
            .iter()
            .map(|r| u64::from(r.width) * u64::from(r.height))
            .sum();
        assert_eq!(total_pixels, 40);

        let straddling = [
            PixelRect {
                x: 62,
                y: 62,
                width: 6,
                height: 6,
            },
            PixelRect {
                x: 63,
                y: 63,
                width: 2,
                height: 2,
            },
        ];
        coalesce_stain_dirty_rects(&straddling, 256, 256, &mut out);
        assert_eq!(out.len(), 4);
        let straddle_pixels: u64 = out
            .iter()
            .map(|r| u64::from(r.width) * u64::from(r.height))
            .sum();
        assert_eq!(straddle_pixels, 36);

        let surface = M3TerrainStainSurface::new(128, 128, 8, 8, vec![200u8; 128 * 128 * 4]);
        let mut coalescer = M3StainDirtyCoalescer::default();
        let mut uploaded_bytes = 0usize;
        coalescer.upload_dirty_rects(
            &surface,
            &[PixelRect {
                x: 0,
                y: 0,
                width: 16,
                height: 16,
            }],
            |r, rgba| {
                assert_eq!(rgba.len(), (r.width * r.height * 4) as usize);
                uploaded_bytes += rgba.len();
            },
        );
        assert_eq!(uploaded_bytes, 16 * 16 * 4);
        let cap_after_first = coalescer.staging_capacity();
        assert!(cap_after_first >= 16 * 16 * 4);
        coalescer.upload_dirty_rects(
            &surface,
            &[PixelRect {
                x: 4,
                y: 4,
                width: 2,
                height: 2,
            }],
            |r, rgba| {
                assert_eq!(rgba.len(), (r.width * r.height * 4) as usize);
            },
        );
        assert_eq!(coalescer.staging_capacity(), cap_after_first);
    }
}
