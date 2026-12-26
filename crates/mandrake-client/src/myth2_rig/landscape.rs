use crate::corpse;
use crate::landscape_edit::apply_landscape_edit;
use crate::model_instances::{
    ModelInstance, animating_shadow_overlays, changed_animating_shadow_rects,
};
use crate::scenery_billboards::{ObjectShadow, scale_darken_overlay};
use crate::sprite_manager::ClientSpriteManager;
use mandrake_common::LocalRandom;
use mandrake_render::{LandscapeTexture, TerrainMesh};
use mandrake_tag::MeshTag;
use mandrake_tag::collection::TerrainTexture;
use mandrake_view::camera::Camera;
use mandrake_view::landscape::{
    LandscapeTexels, OverlayDiffScratch, OverlayGrid, PixelRect, ShadeOverlay,
    changed_overlay_rects_into,
};

use super::CELL_SIZE;

// D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT is 512 bytes; keeping every copy
// offset 512-byte aligned avoids DX12's intermediate copy-buffer fallback
// and its upstream wgpu-hal allocation leak.
pub(super) const TEXTURE_COPY_OFFSET_ALIGNMENT: usize = 512;

pub(super) fn update_water_terrain(
    water: &mut mandrake_render::water::WaterShading,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mesh: &MeshTag,
    terrain_mesh: &mut TerrainMesh,
) {
    let lowered = terrain_mesh.lowered_vertices(mesh);
    terrain_mesh.extend_shadow_bounds_for_lowered(&lowered);
    water.update_terrain(device, queue, mesh, terrain_mesh);
}

#[derive(Default)]
pub(crate) struct LandscapeUpload {
    pub(super) bytes: Vec<u8>,
    pub(super) copies: Vec<(PixelRect, u64)>,
}

impl LandscapeUpload {
    pub(crate) fn clear(&mut self) {
        self.bytes.clear();
        self.copies.clear();
    }

    pub(super) fn padded_row(rect: PixelRect) -> usize {
        (rect.width as usize * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize)
    }

    #[cfg(test)]
    pub(crate) fn add(&mut self, rect: PixelRect, rgba: &[u8]) {
        let row = rect.width as usize * 4;
        self.add_with(rect, |dst, padded| {
            for (y, line) in rgba.chunks_exact(row).enumerate() {
                let start = y * padded;
                dst[start..start + row].copy_from_slice(line);
            }
        });
    }

    pub(crate) fn add_with(&mut self, rect: PixelRect, fill: impl FnOnce(&mut [u8], usize)) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        let padded = Self::padded_row(rect);
        let offset = self
            .bytes
            .len()
            .next_multiple_of(TEXTURE_COPY_OFFSET_ALIGNMENT);
        let end = offset + rect.height as usize * padded;
        self.bytes.resize(end, 0);
        self.copies.push((rect, offset as u64));
        fill(&mut self.bytes[offset..end], padded);
    }

    #[cfg(test)]
    pub(crate) fn apply_to_rgba(&self, dst: &mut [u8], tex_w: u32) {
        let tex_stride = tex_w as usize * 4;
        for &(rect, offset) in &self.copies {
            let row = rect.width as usize * 4;
            let padded = Self::padded_row(rect);
            let base = offset as usize;
            for y in 0..rect.height as usize {
                let src = &self.bytes[base + y * padded..base + y * padded + row];
                let dst_off = (rect.y as usize + y) * tex_stride + rect.x as usize * 4;
                dst[dst_off..dst_off + row].copy_from_slice(src);
            }
        }
    }

    pub(crate) fn encode_into(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        texture: &mut LandscapeTexture,
    ) {
        if self.copies.is_empty() {
            return;
        }
        let (gpu_tex, staging) = texture.texture_and_staging_mut();
        if !staging.upload(device, queue, &self.bytes) {
            return;
        }
        let Some(buffer) = staging.buffer() else {
            return;
        };
        Self::encode_copies(&self.copies, encoder, buffer, gpu_tex);
    }

    fn encode_copies(
        copies: &[(PixelRect, u64)],
        encoder: &mut wgpu::CommandEncoder,
        buffer: &wgpu::Buffer,
        texture: &wgpu::Texture,
    ) {
        let tex_w = texture.width();
        let tex_h = texture.height();
        for &(rect, offset) in copies {
            if rect.width == 0
                || rect.height == 0
                || rect.x.checked_add(rect.width).is_none_or(|x1| x1 > tex_w)
                || rect.y.checked_add(rect.height).is_none_or(|y1| y1 > tex_h)
            {
                continue;
            }
            let to = wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.x,
                    y: rect.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            };
            let size = wgpu::Extent3d {
                width: rect.width,
                height: rect.height,
                depth_or_array_layers: 1,
            };
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some(Self::padded_row(rect) as u32),
                        rows_per_image: None,
                    },
                },
                to,
                size,
            );
        }
    }
}

const DEFERRED_TILE_SHIFT: u32 = 6;
pub(super) const DEFERRED_TILE_SIZE: u32 = 1 << DEFERRED_TILE_SHIFT;
const FRUSTUM_PAD_XY: f32 = 2.0;
const FRUSTUM_PAD_Y: f32 = 4.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct DeferredTileRect {
    x0: u8,
    y0: u8,
    x1: u8,
    y1: u8,
}

impl DeferredTileRect {
    const EMPTY: Self = Self {
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    };

    fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    fn from_clipped(tx: u32, ty: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> Self {
        let ox = tx * DEFERRED_TILE_SIZE;
        let oy = ty * DEFERRED_TILE_SIZE;
        Self {
            x0: (x0 - ox) as u8,
            y0: (y0 - oy) as u8,
            x1: (x1 - ox) as u8,
            y1: (y1 - oy) as u8,
        }
    }

    fn contains(self, other: Self) -> bool {
        !self.is_empty()
            && self.x0 <= other.x0
            && self.y0 <= other.y0
            && self.x1 >= other.x1
            && self.y1 >= other.y1
    }

    fn union(&mut self, other: Self) -> bool {
        if self.is_empty() {
            *self = other;
            true
        } else {
            self.x0 = self.x0.min(other.x0);
            self.y0 = self.y0.min(other.y0);
            self.x1 = self.x1.max(other.x1);
            self.y1 = self.y1.max(other.y1);
            false
        }
    }

    fn into_pixel_rect(self, tx: u32, ty: u32) -> PixelRect {
        let ox = tx * DEFERRED_TILE_SIZE;
        let oy = ty * DEFERRED_TILE_SIZE;
        PixelRect {
            x: ox + u32::from(self.x0),
            y: oy + u32::from(self.y0),
            width: u32::from(self.x1 - self.x0),
            height: u32::from(self.y1 - self.y0),
        }
    }
}

#[derive(Default)]
pub(crate) struct DeferredLandscapeTiles {
    tex_w: u32,
    tex_h: u32,
    pub(super) tiles_x: u32,
    tiles_y: u32,
    pub(super) aabbs: Vec<[f32; 6]>,
    deferred: Vec<DeferredTileRect>,
    visible: Vec<bool>,
    pub(super) deferred_count: usize,
    scratch_dirty: Vec<PixelRect>,
}

impl DeferredLandscapeTiles {
    pub(crate) fn from_grid(
        cell_w: u32,
        cell_h: u32,
        cell_size: f32,
        tex_w: u32,
        tex_h: u32,
        cell_y_bounds: impl Fn(u32, u32) -> Option<(f32, f32)>,
    ) -> Self {
        let tiles_x = tex_w.div_ceil(DEFERRED_TILE_SIZE);
        let tiles_y = tex_h.div_ceil(DEFERRED_TILE_SIZE);
        let count = (tiles_x * tiles_y) as usize;
        let half_w = cell_w as f32 * cell_size * 0.5;
        let half_d = cell_h as f32 * cell_size * 0.5;
        let pad_xy = FRUSTUM_PAD_XY * cell_size.max(1.0);
        let px_to_cell_x = if tex_w > 0 {
            cell_w as f32 / tex_w as f32
        } else {
            0.0
        };
        let px_to_cell_y = if tex_h > 0 {
            cell_h as f32 / tex_h as f32
        } else {
            0.0
        };
        let mut aabbs = Vec::with_capacity(count);
        for ty in 0..tiles_y {
            let py0 = ty * DEFERRED_TILE_SIZE;
            let py1 = (py0 + DEFERRED_TILE_SIZE).min(tex_h);
            let r0 = ((py0 as f32 * px_to_cell_y).floor() as u32).saturating_sub(2);
            let r1 = ((py1 as f32 * px_to_cell_y).ceil() as u32 + 2).min(cell_h);
            let z0 = py0 as f32 * px_to_cell_y * cell_size - half_d - pad_xy;
            let z1 = py1 as f32 * px_to_cell_y * cell_size - half_d + pad_xy;
            for tx in 0..tiles_x {
                let px0 = tx * DEFERRED_TILE_SIZE;
                let px1 = (px0 + DEFERRED_TILE_SIZE).min(tex_w);
                let c0 = ((px0 as f32 * px_to_cell_x).floor() as u32).saturating_sub(2);
                let c1 = ((px1 as f32 * px_to_cell_x).ceil() as u32 + 2).min(cell_w);
                // Terrain render space mirrors X (`x = half_w - col * cell_size`) while Z grows with row.
                let x0 = half_w - px1 as f32 * px_to_cell_x * cell_size - pad_xy;
                let x1 = half_w - px0 as f32 * px_to_cell_x * cell_size + pad_xy;
                let mut min_y = f32::INFINITY;
                let mut max_y = f32::NEG_INFINITY;
                for r in r0..r1 {
                    for c in c0..c1 {
                        if let Some((lo, hi)) = cell_y_bounds(c, r) {
                            min_y = min_y.min(lo);
                            max_y = max_y.max(hi);
                        }
                    }
                }
                if !min_y.is_finite() || !max_y.is_finite() {
                    min_y = -64.0;
                    max_y = 64.0;
                }
                aabbs.push([x0, x1, min_y - FRUSTUM_PAD_Y, max_y + FRUSTUM_PAD_Y, z0, z1]);
            }
        }
        Self {
            tex_w,
            tex_h,
            tiles_x,
            tiles_y,
            aabbs,
            deferred: vec![DeferredTileRect::EMPTY; count],
            visible: vec![false; count],
            deferred_count: 0,
            scratch_dirty: Vec::new(),
        }
    }

    pub(super) fn from_mesh(mesh_tag: &MeshTag, tex_w: u32, tex_h: u32) -> Self {
        let cell_w = u32::from(mesh_tag.cell_width);
        let cell_h = u32::from(mesh_tag.cell_height);
        Self::from_grid(cell_w, cell_h, CELL_SIZE, tex_w, tex_h, |c, r| {
            let cell = mesh_tag.cells.get((r * cell_w + c) as usize)?;
            let ph = f32::from(cell.physical_height) / 512.0;
            let mh = f32::from(cell.media_height) / 512.0;
            Some((ph.min(mh), ph.max(mh)))
        })
    }

    pub(crate) fn has_deferred(&self) -> bool {
        self.deferred_count > 0
    }

    #[cfg(test)]
    pub(crate) fn aabb_of(&self, tx: u32, ty: u32) -> [f32; 6] {
        self.aabbs[(ty * self.tiles_x + tx) as usize]
    }

    pub(crate) fn expand_cell_y(&mut self, col: u32, row: u32, cell_w: u32, cell_h: u32, y: f32) {
        if self.aabbs.is_empty() || cell_w == 0 || cell_h == 0 {
            return;
        }
        let px_per_cell_x = self.tex_w as f32 / cell_w as f32;
        let px_per_cell_y = self.tex_h as f32 / cell_h as f32;
        let px0 = ((col.saturating_sub(2) as f32 * px_per_cell_x).floor() as u32).min(self.tex_w);
        let px1 = ((((col + 3).min(cell_w) as f32) * px_per_cell_x).ceil() as u32).min(self.tex_w);
        let py0 = ((row.saturating_sub(2) as f32 * px_per_cell_y).floor() as u32).min(self.tex_h);
        let py1 = ((((row + 3).min(cell_h) as f32) * px_per_cell_y).ceil() as u32).min(self.tex_h);
        if px0 >= px1 || py0 >= py1 {
            return;
        }
        let tx0 = px0 >> DEFERRED_TILE_SHIFT;
        let tx1 = (px1 - 1) >> DEFERRED_TILE_SHIFT;
        let ty0 = py0 >> DEFERRED_TILE_SHIFT;
        let ty1 = (py1 - 1) >> DEFERRED_TILE_SHIFT;
        let lo = y - FRUSTUM_PAD_Y;
        let hi = y + FRUSTUM_PAD_Y;
        for ty in ty0..=ty1 {
            let row_base = (ty * self.tiles_x) as usize;
            for tx in tx0..=tx1 {
                let aabb = &mut self.aabbs[row_base + tx as usize];
                aabb[2] = aabb[2].min(lo);
                aabb[3] = aabb[3].max(hi);
            }
        }
    }

    fn frustum_planes(camera: &Camera, scene_size: (u32, u32)) -> Option<[[f32; 4]; 6]> {
        if scene_size.0 == 0 || scene_size.1 == 0 {
            return None;
        }
        let vp = camera.view_proj_matrix(scene_size.0 as f32 / scene_size.1 as f32);
        let m = vp.cols;
        let row = |r: usize| [m[0][r], m[1][r], m[2][r], m[3][r]];
        let r0 = row(0);
        let r1 = row(1);
        let r2 = row(2);
        let r3 = row(3);
        let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
        let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
        let planes = [
            add(r3, r0),
            sub(r3, r0),
            add(r3, r1),
            sub(r3, r1),
            r2,
            sub(r3, r2),
        ];
        planes
            .iter()
            .all(|p| p.iter().all(|v| v.is_finite()))
            .then_some(planes)
    }

    fn aabb_visible(aabb: &[f32; 6], planes: &[[f32; 4]; 6]) -> bool {
        let [x0, x1, y0, y1, z0, z1] = *aabb;
        for &[a, b, c, d] in planes {
            let px = if a >= 0.0 { x1 } else { x0 };
            let py = if b >= 0.0 { y1 } else { y0 };
            let pz = if c >= 0.0 { z1 } else { z0 };
            if a * px + b * py + c * pz + d < 0.0 {
                return false;
            }
        }
        true
    }

    fn mark_deferred_local(&mut self, idx: usize, local: DeferredTileRect) {
        if self.deferred[idx].union(local) {
            self.deferred_count += 1;
        }
    }

    fn flush_tiles(&mut self, dirty: &mut Vec<PixelRect>, only_visible: bool) {
        if self.deferred_count == 0 {
            return;
        }
        let tiles_x = self.tiles_x;
        for ty in 0..self.tiles_y {
            let row_base = (ty * tiles_x) as usize;
            let mut run: Option<PixelRect> = None;
            for tx in 0..tiles_x {
                let idx = row_base + tx as usize;
                let rect = self.deferred[idx];
                if !rect.is_empty() && (!only_visible || self.visible[idx]) {
                    self.deferred[idx] = DeferredTileRect::EMPTY;
                    self.deferred_count -= 1;
                    let next = rect.into_pixel_rect(tx, ty);
                    match run.as_mut() {
                        Some(cur)
                            if cur.x + cur.width == next.x
                                && cur.y == next.y
                                && cur.height == next.height =>
                        {
                            cur.width += next.width;
                        }
                        Some(cur) => {
                            dirty.push(*cur);
                            *cur = next;
                        }
                        None => run = Some(next),
                    }
                } else if let Some(cur) = run.take() {
                    dirty.push(cur);
                }
            }
            if let Some(cur) = run {
                dirty.push(cur);
            }
            if self.deferred_count == 0 {
                break;
            }
        }
    }

    pub(crate) fn filter_dirty(
        &mut self,
        dirty: &mut Vec<PixelRect>,
        camera: &Camera,
        scene_size: (u32, u32),
    ) {
        if self.aabbs.is_empty() || (dirty.is_empty() && self.deferred_count == 0) {
            return;
        }
        let Some(planes) = Self::frustum_planes(camera, scene_size) else {
            self.flush_tiles(dirty, false);
            return;
        };

        for (vis, aabb) in self.visible.iter_mut().zip(&self.aabbs) {
            *vis = Self::aabb_visible(aabb, &planes);
        }

        let tiles_x = self.tiles_x;
        let tex_w = self.tex_w;
        let tex_h = self.tex_h;
        self.scratch_dirty.clear();
        std::mem::swap(&mut self.scratch_dirty, dirty);

        for i in 0..self.scratch_dirty.len() {
            let r = self.scratch_dirty[i];
            if r.width == 0 || r.height == 0 || r.x >= tex_w || r.y >= tex_h {
                continue;
            }
            let rx1 = (r.x + r.width).min(tex_w);
            let ry1 = (r.y + r.height).min(tex_h);
            let tx0 = r.x >> DEFERRED_TILE_SHIFT;
            let tx1 = (rx1 - 1) >> DEFERRED_TILE_SHIFT;
            let ty0 = r.y >> DEFERRED_TILE_SHIFT;
            let ty1 = (ry1 - 1) >> DEFERRED_TILE_SHIFT;

            let mut any_vis = false;
            let mut all_vis = true;
            for ty in ty0..=ty1 {
                let row_base = (ty * tiles_x) as usize;
                for tx in tx0..=tx1 {
                    if self.visible[row_base + tx as usize] {
                        any_vis = true;
                    } else {
                        all_vis = false;
                    }
                }
            }
            if all_vis {
                dirty.push(PixelRect {
                    x: r.x,
                    y: r.y,
                    width: rx1 - r.x,
                    height: ry1 - r.y,
                });
            } else if !any_vis {
                for ty in ty0..=ty1 {
                    let row_base = (ty * tiles_x) as usize;
                    let cy0 = (ty * DEFERRED_TILE_SIZE).max(r.y);
                    let cy1 = ((ty + 1) * DEFERRED_TILE_SIZE).min(ry1);
                    for tx in tx0..=tx1 {
                        let cx0 = (tx * DEFERRED_TILE_SIZE).max(r.x);
                        let cx1 = ((tx + 1) * DEFERRED_TILE_SIZE).min(rx1);
                        let local = DeferredTileRect::from_clipped(tx, ty, cx0, cy0, cx1, cy1);
                        self.mark_deferred_local(row_base + tx as usize, local);
                    }
                }
            } else {
                for ty in ty0..=ty1 {
                    let row_base = (ty * tiles_x) as usize;
                    let cy0 = (ty * DEFERRED_TILE_SIZE).max(r.y);
                    let cy1 = ((ty + 1) * DEFERRED_TILE_SIZE).min(ry1);
                    for tx in tx0..=tx1 {
                        let idx = row_base + tx as usize;
                        let cx0 = (tx * DEFERRED_TILE_SIZE).max(r.x);
                        let cx1 = ((tx + 1) * DEFERRED_TILE_SIZE).min(rx1);
                        let local = DeferredTileRect::from_clipped(tx, ty, cx0, cy0, cx1, cy1);
                        if self.visible[idx] {
                            if !self.deferred[idx].contains(local) {
                                dirty.push(PixelRect {
                                    x: cx0,
                                    y: cy0,
                                    width: cx1 - cx0,
                                    height: cy1 - cy0,
                                });
                            }
                        } else {
                            self.mark_deferred_local(idx, local);
                        }
                    }
                }
            }
        }

        self.flush_tiles(dirty, true);
    }
}

#[derive(Default)]
pub(crate) struct StaticShadowGridCache {
    pub(crate) grid: OverlayGrid,
    ptr: usize,
    len: usize,
    map_size: (u32, u32),
    darken_scale_256: u16,
    pub(crate) valid: bool,
}

impl StaticShadowGridCache {
    pub(crate) fn ensure(
        &mut self,
        static_shadows: &[ObjectShadow],
        map_w: u32,
        map_h: u32,
        darken_scale_256: u16,
        force_rebuild: bool,
    ) {
        let ptr = static_shadows.as_ptr() as usize;
        let len = static_shadows.len();
        if !self.valid
            || force_rebuild
            || self.ptr != ptr
            || self.len != len
            || self.map_size != (map_w, map_h)
            || self.darken_scale_256 != darken_scale_256
        {
            self.grid.build(
                static_shadows
                    .iter()
                    .map(|s| s.overlay_scaled(darken_scale_256)),
                map_w,
                map_h,
            );
            self.ptr = ptr;
            self.len = len;
            self.map_size = (map_w, map_h);
            self.darken_scale_256 = darken_scale_256;
            self.valid = true;
        }
    }
}

pub(crate) fn resolve_water_map_rgba<'a>(
    water_color_texture: Option<&TerrainTexture>,
    bed: Option<&TerrainTexture>,
    original: &TerrainTexture,
    texels: &LandscapeTexels,
    rgba: &'a [u8],
    shading: &mandrake_tag::LandscapeShading,
    overlays: &[ShadeOverlay<'_>],
) -> std::borrow::Cow<'a, [u8]> {
    if let Some(wtex) = water_color_texture
        .filter(|wtex| (wtex.width, wtex.height) == (texels.width, texels.height))
    {
        let stock_texels = LandscapeTexels::new(wtex, shading);
        return std::borrow::Cow::Owned(stock_texels.rgba(overlays));
    }
    if bed.is_some() {
        return std::borrow::Cow::Owned(crate::water_bed::painted_rgba(
            rgba,
            texels,
            &original.color_index,
        ));
    }
    std::borrow::Cow::Borrowed(rgba)
}

pub(super) fn repainted_water_bed(
    terrain_texture: Option<&TerrainTexture>,
    water: Option<&mandrake_render::water::WaterShading>,
    water_settings: Option<&mandrake_view::water::WaterSettings>,
    media: Option<&crate::media::MapMedia>,
    mesh_tag: &MeshTag,
) -> Option<TerrainTexture> {
    match (terrain_texture, water, water_settings, media) {
        (Some(tex), Some(_), Some(settings), Some(map)) if settings.river_bed => {
            crate::water_bed::repainted_texture(tex, mesh_tag, &map.coverage)
        }
        _ => None,
    }
}

pub(super) struct LandscapeChangeContext<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) sprite_mgr: &'a ClientSpriteManager,
    pub(super) model_instances: &'a [ModelInstance],
    pub(super) static_shadows: &'a [ObjectShadow],
    pub(super) landscape: &'a mut Option<(LandscapeTexels, LandscapeTexture)>,
    pub(super) scenery_shadow_rects: &'a mut Vec<PixelRect>,
    pub(super) landscape_upload: &'a mut LandscapeUpload,
    pub(super) static_shadow_grid: &'a mut StaticShadowGridCache,
    pub(super) overlay_diff_scratch: &'a mut OverlayDiffScratch,
    pub(super) deferred_tiles: &'a mut DeferredLandscapeTiles,
    pub(super) camera: &'a Camera,
    pub(super) scene_size: (u32, u32),
    pub(super) landscape_edits_applied: &'a mut usize,
    pub(super) stain_random: &'a mut LocalRandom,
    pub(super) moving_shadows: &'a mut Vec<ObjectShadow>,
    pub(super) baked_shadow_scale_256: &'a mut u16,
}

pub(crate) fn shadows_equal_scaled(
    a: &[ObjectShadow],
    scale_a: u16,
    b: &[ObjectShadow],
    scale_b: u16,
) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.overlay_scaled(scale_a) == y.overlay_scaled(scale_b))
}

pub(super) fn upload_landscape_changes(
    ctx: LandscapeChangeContext<'_>,
    landscape_edits: &[corpse::LandscapeEdit],
    moving_shadows: Vec<ObjectShadow>,
    next_baked_shadow_scale: u16,
    encoder: &mut wgpu::CommandEncoder,
) {
    let prev_scale = *ctx.baked_shadow_scale_256;
    let scale_changed = prev_scale != next_baked_shadow_scale;
    *ctx.baked_shadow_scale_256 = next_baked_shadow_scale;
    let shadows_changed = scale_changed
        || !shadows_equal_scaled(
            ctx.moving_shadows,
            prev_scale,
            &moving_shadows,
            next_baked_shadow_scale,
        );
    if let Some((texels, texture)) = ctx.landscape {
        let mut dirty = std::mem::take(ctx.scenery_shadow_rects);
        if scale_changed {
            ctx.static_shadow_grid.valid = false;
            let old_static: Vec<ShadeOverlay<'_>> = ctx
                .static_shadows
                .iter()
                .map(|s| s.overlay_scaled(prev_scale))
                .collect();
            let new_static: Vec<ShadeOverlay<'_>> = ctx
                .static_shadows
                .iter()
                .map(|s| s.overlay_scaled(next_baked_shadow_scale))
                .collect();
            changed_overlay_rects_into(
                &old_static,
                &new_static,
                texels.width,
                texels.height,
                ctx.overlay_diff_scratch,
                &mut dirty,
            );
        } else if !dirty.is_empty() {
            ctx.static_shadow_grid.valid = false;
        }
        for edit in &landscape_edits[*ctx.landscape_edits_applied..] {
            dirty.extend(apply_landscape_edit(
                ctx.sprite_mgr,
                texels,
                edit,
                ctx.stain_random,
            ));
        }
        *ctx.landscape_edits_applied = landscape_edits.len();
        let moving = if shadows_changed {
            let shown: Vec<ShadeOverlay<'_>> = ctx
                .moving_shadows
                .iter()
                .map(|s| s.overlay_scaled(prev_scale))
                .collect();
            let moving: Vec<ShadeOverlay<'_>> = moving_shadows
                .iter()
                .map(|s| s.overlay_scaled(next_baked_shadow_scale))
                .collect();
            changed_overlay_rects_into(
                &shown,
                &moving,
                texels.width,
                texels.height,
                ctx.overlay_diff_scratch,
                &mut dirty,
            );
            Some(moving)
        } else {
            None
        };
        dirty.extend(changed_animating_shadow_rects(
            ctx.model_instances,
            texels.width,
            texels.height,
        ));
        ctx.deferred_tiles
            .filter_dirty(&mut dirty, ctx.camera, ctx.scene_size);
        if !dirty.is_empty() {
            ctx.static_shadow_grid.ensure(
                ctx.static_shadows,
                texels.width,
                texels.height,
                next_baked_shadow_scale,
                false,
            );
            let mut dynamic_overlays = moving.unwrap_or_else(|| {
                moving_shadows
                    .iter()
                    .map(|s| s.overlay_scaled(next_baked_shadow_scale))
                    .collect()
            });
            dynamic_overlays.extend(
                animating_shadow_overlays(ctx.model_instances)
                    .into_iter()
                    .map(|o| scale_darken_overlay(o, next_baked_shadow_scale)),
            );
            ctx.landscape_upload.clear();
            texels.rebuild_regions_with_static(
                &mut dirty,
                &ctx.static_shadow_grid.grid,
                |i| ctx.static_shadows[i].overlay_scaled(next_baked_shadow_scale),
                &dynamic_overlays,
                |rect, write_rgba| {
                    ctx.landscape_upload
                        .add_with(rect, |dst, padded| write_rgba(dst, padded));
                },
            );
            ctx.landscape_upload
                .encode_into(ctx.device, ctx.queue, encoder, texture);
        }
        dirty.clear();
        *ctx.scenery_shadow_rects = dirty;
    }
    if shadows_changed {
        *ctx.moving_shadows = moving_shadows;
    }
}
