use super::grid::{OverlayGrid, bounding_rect, merge_overlapping_rects};
use super::{
    MYTH2_FOOTSTEP_SHADE, PixelRect, SUBMESH_PIXELS, ShadeOverlay, WORLD_UNITS_PER_PIXEL_SHIFT,
};
use mandrake_tag::collection::TerrainTexture;

#[derive(Clone, Debug)]
pub struct LandscapeTexels {
    pub width: u32,
    pub height: u32,
    pub(super) color_index: Vec<u8>,
    pub(super) shade: Vec<u8>,
    pub(super) table: Vec<[u8; 3]>,
    pub(super) table_rgba: Vec<u32>,
    pub(super) palette16: [[u16; 3]; 256],
    pub(super) color_count: usize,
    pub(super) blend: Option<Vec<u8>>,
    pub(super) blood_remap: Option<Box<[u8; 256]>>,
    pub(super) shown_shade: Vec<u8>,
    pub(super) color_dirty_bits: Vec<u64>,
    pub(super) color_dirty_count: usize,
    pub(super) scratch: RegionScratch,
}

#[derive(Clone, Debug, Default)]
pub(super) struct RegionScratch {
    pub(super) shade: Vec<u8>,
    pub(super) rgba: Vec<u8>,
    pub(super) row_hv: Vec<i16>,
    pub(super) grid: OverlayGrid,
    pub(super) hits: Vec<u32>,
    pub(super) static_hits: Vec<u32>,
}

pub(super) fn pack_table_rgba(table: &[[u8; 3]]) -> Vec<u32> {
    table
        .iter()
        .map(|&[r, g, b]| u32::from_ne_bytes([r, g, b, 255]))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StainBitmap {
    pub width: u16,
    pub height: u16,
    pub key_x: i16,
    pub key_y: i16,
    pub color: Vec<u8>,
    pub mask: Vec<u8>,
}

pub(super) fn closest_color(table: &[[u16; 3]], color: [u16; 3]) -> u8 {
    let mut best = i32::MAX;
    let mut found = 0u8;
    for (i, c) in table.iter().enumerate() {
        let d = |k: usize| (i32::from(color[k]) - i32::from(c[k])) >> 4;
        let (r, g, b) = (d(0), d(1), d(2));
        let e = 2 * r * r + 5 * g * g + b * b;
        if i == 0 || e < best {
            best = e;
            found = i as u8;
        }
    }
    found
}

pub(super) fn build_blend_table(colors: &[[u16; 3]]) -> Vec<u8> {
    let n = colors.len();
    let mut table = vec![0u8; 65536];
    for b in 0..n {
        for a in 0..n {
            table[a << 8 | b] = if a == 0 {
                b as u8
            } else if b == 0 {
                a as u8
            } else {
                let avg =
                    |k: usize| ((u32::from(colors[b][k]) + u32::from(colors[a][k])) >> 1) as u16;
                closest_color(colors, [avg(0), avg(1), avg(2)])
            };
        }
    }
    table
}

impl LandscapeTexels {
    pub fn new(texture: &TerrainTexture, shading: &mandrake_tag::LandscapeShading) -> Self {
        Self::with_table(texture, &texture.shading_table(shading))
    }

    pub fn with_table(
        texture: &TerrainTexture,
        table: &mandrake_tag::LandscapeShadingTable,
    ) -> Self {
        let rgb = table.rgb8();
        let table_rgba = pack_table_rgba(&rgb);
        Self {
            width: texture.width,
            height: texture.height,
            color_index: texture.color_index.clone(),
            shade: texture.shadow_map.clone(),
            table: rgb,
            table_rgba,
            palette16: texture.palette16,
            color_count: texture.color_count,
            blend: None,
            blood_remap: texture.blood_remap.clone(),
            shown_shade: Vec::new(),
            color_dirty_bits: Vec::new(),
            color_dirty_count: 0,
            scratch: RegionScratch::default(),
        }
    }

    pub fn prepare_stains(&mut self) {
        let colors = &self.palette16[..self.color_count.min(256)];
        self.blend.get_or_insert_with(|| build_blend_table(colors));
    }

    pub fn set_blend_table(&mut self, table: Vec<u8>) {
        if table.len() == 1 << 16 {
            self.blend = Some(table);
        }
    }

    pub fn color_index(&self) -> &[u8] {
        &self.color_index
    }

    pub fn shade(&self) -> &[u8] {
        &self.shade
    }

    pub fn table(&self) -> &[[u8; 3]] {
        &self.table
    }

    fn submesh_pixel(&self, x: i32, y: i32) -> Option<(u32, u32)> {
        let row_submeshes = (self.width / SUBMESH_PIXELS) as i32;
        let submesh = (x >> 14) + (y >> 14) * row_submeshes;
        if submesh < 0 || submesh >= row_submeshes * (self.height / SUBMESH_PIXELS) as i32 {
            return None;
        }
        Some((
            (submesh % row_submeshes) as u32 * SUBMESH_PIXELS
                + (x >> WORLD_UNITS_PER_PIXEL_SHIFT & 0xff) as u32,
            (submesh / row_submeshes) as u32 * SUBMESH_PIXELS
                + (y >> WORLD_UNITS_PER_PIXEL_SHIFT & 0xff) as u32,
        ))
    }

    pub fn footstep(
        &mut self,
        point: (i32, i32),
        random: &mut dyn FnMut() -> u16,
    ) -> Option<PixelRect> {
        self.footstep_above(point, MYTH2_FOOTSTEP_SHADE, random)
    }

    pub fn footstep_above(
        &mut self,
        (x, y): (i32, i32),
        threshold: u8,
        random: &mut dyn FnMut() -> u16,
    ) -> Option<PixelRect> {
        let (px, py) = self.submesh_pixel(x, y)?;
        let shade = &mut self.shade[(py * self.width + px) as usize];
        if *shade <= threshold {
            return None;
        }
        *shade -= 6 + (random() & 3) as u8;
        Some(PixelRect {
            x: px,
            y: py,
            width: 1,
            height: 1,
        })
    }

    pub fn bloody_mesh(
        &mut self,
        (x, y): (i32, i32),
        is_media: &dyn Fn(i32, i32) -> bool,
        random: &mut dyn FnMut() -> u16,
    ) -> Option<PixelRect> {
        let table = self.blood_remap.as_ref()?;
        if is_media(
            x >> WORLD_UNITS_PER_PIXEL_SHIFT,
            y >> WORLD_UNITS_PER_PIXEL_SHIFT,
        ) {
            return None;
        }
        let (px, py) = self.submesh_pixel(x, y)?;
        let o = (py * self.width + px) as usize;
        let new = table[usize::from(self.color_index[o])];
        if new == self.color_index[o] {
            return None;
        }
        self.color_index[o] = new;
        self.mark_color_dirty(o);
        if self.shade[o] > 0x28 {
            self.shade[o] -= 6 + (random() & 7) as u8;
        }
        Some(PixelRect {
            x: px,
            y: py,
            width: 1,
            height: 1,
        })
    }

    pub fn apply_stain(
        &mut self,
        stain: &StainBitmap,
        color_table: &[[u16; 4]],
        point: (i32, i32),
        mirror: (bool, bool),
        is_media: &dyn Fn(i32, i32) -> bool,
    ) -> Option<PixelRect> {
        let remap = self.stain_remap(color_table);
        self.apply_stain_remapped(stain, &remap, point, mirror, is_media)
    }

    pub fn stain_remap(&self, color_table: &[[u16; 4]]) -> [u8; 256] {
        let colors = &self.palette16[..self.color_count.min(256)];
        let mut remap = [0u8; 256];
        for (i, c) in color_table.iter().enumerate().take(256).skip(1) {
            remap[i] = closest_color(colors, [c[0], c[1], c[2]]);
        }
        remap
    }

    pub fn apply_stain_remapped(
        &mut self,
        stain: &StainBitmap,
        remap: &[u8; 256],
        (x, y): (i32, i32),
        mirror: (bool, bool),
        is_media: &dyn Fn(i32, i32) -> bool,
    ) -> Option<PixelRect> {
        let colors = &self.palette16[..self.color_count.min(256)];
        let blend = self.blend.get_or_insert_with(|| build_blend_table(colors));
        let (w, h) = (i32::from(stain.width), i32::from(stain.height));
        let x0 = (x >> WORLD_UNITS_PER_PIXEL_SHIFT) - i32::from(stain.key_x);
        let y0 = (y >> WORLD_UNITS_PER_PIXEL_SHIFT) - i32::from(stain.key_y);
        let (map_w, map_h) = (self.width as i32, self.height as i32);
        for row in 0..h {
            let py = y0 + row;
            if py < 0 || py >= map_h {
                continue;
            }
            let sy = if mirror.1 { h - 1 - row } else { row };
            for col in 0..w {
                let px = x0 + col;
                if px < 0 || px >= map_w || is_media(px, py) {
                    continue;
                }
                let sx = if mirror.0 { w - 1 - col } else { col };
                let s = (sy * w + sx) as usize;
                let o = (py * map_w + px) as usize;
                let m = i32::from(stain.mask.get(s).copied().unwrap_or(0));
                self.shade[o] = ((i32::from(self.shade[o]) * (255 - m)) >> 8) as u8;
                let c = stain.color.get(s).copied().unwrap_or(0);
                if c != 0 {
                    let dst = usize::from(self.color_index[o]);
                    let blended = blend[dst << 8 | usize::from(remap[usize::from(c)])];
                    if blended != self.color_index[o] {
                        self.color_index[o] = blended;
                        mark_color_dirty_in(
                            self.shown_shade.len(),
                            &mut self.color_dirty_bits,
                            &mut self.color_dirty_count,
                            o,
                        );
                    }
                }
            }
        }
        let (x1, y1) = ((x0 + w).min(map_w), (y0 + h).min(map_h));
        let (x0, y0) = (x0.max(0), y0.max(0));
        (x1 > x0 && y1 > y0).then(|| PixelRect {
            x: x0 as u32,
            y: y0 as u32,
            width: (x1 - x0) as u32,
            height: (y1 - y0) as u32,
        })
    }

    pub fn region_rgba(&self, rect: PixelRect, overlays: &[ShadeOverlay<'_>]) -> Vec<u8> {
        let mut scratch = RegionScratch::default();
        scratch.grid.build_clipped(
            overlays.iter().copied(),
            self.width,
            self.height,
            Some(rect),
        );
        self.build_region(rect, overlays, &mut scratch);
        scratch.rgba
    }

    pub fn rebuild_regions(
        &mut self,
        dirty: &mut Vec<PixelRect>,
        overlays: &[ShadeOverlay<'_>],
        mut upload: impl FnMut(PixelRect, &[u8]),
    ) {
        merge_overlapping_rects(dirty);
        if dirty.is_empty() {
            return;
        }
        let bounds = bounding_rect(dirty);
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch
            .grid
            .build_clipped(overlays.iter().copied(), self.width, self.height, bounds);
        for &rect in dirty.iter() {
            self.build_region(rect, overlays, &mut scratch);
            upload(rect, &scratch.rgba);
        }
        self.scratch = scratch;
    }

    fn mark_color_dirty(&mut self, offset: usize) {
        mark_color_dirty_in(
            self.shown_shade.len(),
            &mut self.color_dirty_bits,
            &mut self.color_dirty_count,
            offset,
        );
    }

    fn take_color_dirty(&mut self, offset: usize) -> bool {
        let word = offset >> 6;
        let bit = 1u64 << (offset & 63);
        if let Some(slot) = self.color_dirty_bits.get_mut(word)
            && *slot & bit != 0
        {
            *slot &= !bit;
            self.color_dirty_count -= 1;
            return true;
        }
        false
    }

    fn diff_and_update_shown(&mut self, rect: PixelRect, shade: &[u8]) -> Option<PixelRect> {
        if self.shown_shade.is_empty() {
            return Some(rect);
        }
        let stride = self.width as usize;
        let (x, y, width, height) = (
            rect.x as usize,
            rect.y as usize,
            rect.width as usize,
            rect.height as usize,
        );
        let mut min_r = height;
        let mut max_r = 0usize;
        let mut min_c = width;
        let mut max_c = 0usize;
        let check_color = self.color_dirty_count > 0;
        for r in 0..height {
            let row_off = (y + r) * stride + x;
            let new_row = &shade[r * width..(r + 1) * width];
            let old_row = &mut self.shown_shade[row_off..row_off + width];
            let mut row_min = width;
            let mut row_max = 0usize;
            if new_row != old_row
                && let Some(first) = new_row.iter().zip(old_row.iter()).position(|(a, b)| a != b)
            {
                let last = new_row
                    .iter()
                    .zip(old_row.iter())
                    .rposition(|(a, b)| a != b)
                    .unwrap_or(first);
                row_min = first;
                row_max = last;
                old_row[first..=last].copy_from_slice(&new_row[first..=last]);
            }
            if check_color {
                for c in 0..width {
                    if self.take_color_dirty(row_off + c) {
                        row_min = row_min.min(c);
                        row_max = row_max.max(c);
                    }
                }
            }
            if row_min < width {
                min_r = min_r.min(r);
                max_r = max_r.max(r);
                min_c = min_c.min(row_min);
                max_c = max_c.max(row_max);
            }
        }
        if min_r >= height {
            return None;
        }
        Some(PixelRect {
            x: (x + min_c) as u32,
            y: (y + min_r) as u32,
            width: (max_c - min_c + 1) as u32,
            height: (max_r - min_r + 1) as u32,
        })
    }

    pub fn rgba_tracking(&mut self, overlays: &[ShadeOverlay<'_>]) -> Vec<u8> {
        let whole = PixelRect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        };
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.grid.build_clipped(
            overlays.iter().copied(),
            self.width,
            self.height,
            Some(whole),
        );
        self.build_region(whole, overlays, &mut scratch);
        self.shown_shade.clear();
        self.shown_shade.extend_from_slice(&scratch.shade);
        self.color_dirty_bits.fill(0);
        self.color_dirty_count = 0;
        let rgba = std::mem::take(&mut scratch.rgba);
        self.scratch = scratch;
        rgba
    }

    pub fn rebuild_regions_with_static<'a>(
        &mut self,
        dirty: &mut Vec<PixelRect>,
        static_grid: &OverlayGrid,
        static_overlay: impl Fn(usize) -> ShadeOverlay<'a>,
        dynamic_overlays: &[ShadeOverlay<'_>],
        mut write_region: impl FnMut(PixelRect, &mut dyn FnMut(&mut [u8], usize)),
    ) {
        merge_overlapping_rects(dirty);
        if dirty.is_empty() {
            return;
        }
        let bounds = bounding_rect(dirty);
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.grid.build_clipped(
            dynamic_overlays.iter().copied(),
            self.width,
            self.height,
            bounds,
        );
        for &rect in dirty.iter() {
            self.shade_region_split(
                rect,
                static_grid,
                &static_overlay,
                dynamic_overlays,
                &mut scratch,
            );
            if let Some(sub) = self.diff_and_update_shown(rect, &scratch.shade) {
                let shade = &scratch.shade;
                write_region(sub, &mut |dst, row_stride| {
                    self.write_subregion_rgba(rect, sub, shade, dst, row_stride);
                });
            }
        }
        self.scratch = scratch;
    }

    fn copy_base_shade(&self, rect: PixelRect, shade: &mut Vec<u8>) {
        let stride = self.width as usize;
        let (x, width) = (rect.x as usize, rect.width as usize);
        let rows = rect.y as usize..(rect.y + rect.height) as usize;
        shade.clear();
        shade.reserve(width * rows.len());
        for y in rows {
            let o = y * stride + x;
            shade.extend_from_slice(&self.shade[o..o + width]);
        }
    }

    fn shade_region_split<'a>(
        &self,
        rect: PixelRect,
        static_grid: &OverlayGrid,
        static_overlay: &impl Fn(usize) -> ShadeOverlay<'a>,
        dynamic_overlays: &[ShadeOverlay<'_>],
        scratch: &mut RegionScratch,
    ) {
        self.copy_base_shade(rect, &mut scratch.shade);
        scratch.grid.find_hits(&rect, &mut scratch.hits);
        static_grid.find_hits(&rect, &mut scratch.static_hits);
        for &i in scratch.hits.iter().rev() {
            let o = &dynamic_overlays[i as usize];
            if !o.mode.drawn_last() {
                o.rasterize_with(&mut scratch.shade, rect, &mut scratch.row_hv);
            }
        }
        for &i in scratch.static_hits.iter().rev() {
            let o = static_overlay(i as usize);
            if !o.mode.drawn_last() {
                o.rasterize_with(&mut scratch.shade, rect, &mut scratch.row_hv);
            }
        }
        if scratch.grid.has_lighten {
            for &i in scratch.hits.iter().rev() {
                let o = &dynamic_overlays[i as usize];
                if o.mode.drawn_last() {
                    o.rasterize_with(&mut scratch.shade, rect, &mut scratch.row_hv);
                }
            }
        }
        if static_grid.has_lighten {
            for &i in scratch.static_hits.iter().rev() {
                let o = static_overlay(i as usize);
                if o.mode.drawn_last() {
                    o.rasterize_with(&mut scratch.shade, rect, &mut scratch.row_hv);
                }
            }
        }
    }

    fn write_region_rgba(&self, rect: PixelRect, shade: &[u8], dst: &mut [u8], row_stride: usize) {
        self.write_subregion_rgba(rect, rect, shade, dst, row_stride);
    }

    fn write_subregion_rgba(
        &self,
        shade_rect: PixelRect,
        sub: PixelRect,
        shade: &[u8],
        dst: &mut [u8],
        row_stride: usize,
    ) {
        let stride = self.width as usize;
        let shade_stride = shade_rect.width as usize;
        let dx = (sub.x - shade_rect.x) as usize;
        let dy = (sub.y - shade_rect.y) as usize;
        let (x, width) = (sub.x as usize, sub.width as usize);
        let height = sub.height as usize;
        let row_bytes = width * 4;
        if let Ok(table) = <&[u32; 65536]>::try_from(self.table_rgba.as_slice()) {
            for r in 0..height {
                let src_o = (sub.y as usize + r) * stride + x;
                let shade_o = (dy + r) * shade_stride + dx;
                let idx_row = &self.color_index[src_o..src_o + width];
                let shade_row = &shade[shade_o..shade_o + width];
                let dst_row = &mut dst[r * row_stride..r * row_stride + row_bytes];
                let mut i = 0usize;
                while i + 4 <= width {
                    let p0 = table[(usize::from(shade_row[i]) << 8) | usize::from(idx_row[i])];
                    let p1 =
                        table[(usize::from(shade_row[i + 1]) << 8) | usize::from(idx_row[i + 1])];
                    let p2 =
                        table[(usize::from(shade_row[i + 2]) << 8) | usize::from(idx_row[i + 2])];
                    let p3 =
                        table[(usize::from(shade_row[i + 3]) << 8) | usize::from(idx_row[i + 3])];
                    let d = &mut dst_row[i * 4..i * 4 + 16];
                    d[0..4].copy_from_slice(&p0.to_ne_bytes());
                    d[4..8].copy_from_slice(&p1.to_ne_bytes());
                    d[8..12].copy_from_slice(&p2.to_ne_bytes());
                    d[12..16].copy_from_slice(&p3.to_ne_bytes());
                    i += 4;
                }
                while i < width {
                    let p = table[(usize::from(shade_row[i]) << 8) | usize::from(idx_row[i])];
                    dst_row[i * 4..i * 4 + 4].copy_from_slice(&p.to_ne_bytes());
                    i += 1;
                }
            }
        } else {
            for r in 0..height {
                let src_o = (sub.y as usize + r) * stride + x;
                let shade_o = (dy + r) * shade_stride + dx;
                let idx_row = &self.color_index[src_o..src_o + width];
                let shade_row = &shade[shade_o..shade_o + width];
                let dst_row = &mut dst[r * row_stride..r * row_stride + row_bytes];
                for (px, (&index, &s)) in dst_row
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(idx_row.iter().zip(shade_row))
                {
                    let rgb = TerrainTexture::texel(&self.table, s, index);
                    px[0] = rgb[0];
                    px[1] = rgb[1];
                    px[2] = rgb[2];
                    px[3] = 255;
                }
            }
        }
    }

    fn build_region(
        &self,
        rect: PixelRect,
        overlays: &[ShadeOverlay<'_>],
        scratch: &mut RegionScratch,
    ) {
        self.copy_base_shade(rect, &mut scratch.shade);
        scratch.grid.find_hits(&rect, &mut scratch.hits);
        for &i in scratch.hits.iter().rev() {
            let o = &overlays[i as usize];
            if !o.mode.drawn_last() {
                o.rasterize_with(&mut scratch.shade, rect, &mut scratch.row_hv);
            }
        }
        if scratch.grid.has_lighten {
            for &i in scratch.hits.iter().rev() {
                let o = &overlays[i as usize];
                if o.mode.drawn_last() {
                    o.rasterize_with(&mut scratch.shade, rect, &mut scratch.row_hv);
                }
            }
        }
        let width = rect.width as usize;
        let len = width * rect.height as usize * 4;
        scratch.rgba.resize(len, 0);
        self.write_region_rgba(rect, &scratch.shade, &mut scratch.rgba, width * 4);
    }

    pub fn rgba(&self, overlays: &[ShadeOverlay<'_>]) -> Vec<u8> {
        self.region_rgba(
            PixelRect {
                x: 0,
                y: 0,
                width: self.width,
                height: self.height,
            },
            overlays,
        )
    }
}

fn mark_color_dirty_in(shown_len: usize, bits: &mut Vec<u64>, count: &mut usize, offset: usize) {
    if shown_len == 0 {
        return;
    }
    let word = offset >> 6;
    let bit = 1u64 << (offset & 63);
    if bits.len() <= word {
        bits.resize(shown_len.div_ceil(64), 0);
    }
    if bits[word] & bit == 0 {
        bits[word] |= bit;
        *count += 1;
    }
}
