use super::atlas_pack::pack_pages_into_buffers;
#[cfg(not(target_arch = "wasm32"))]
use super::atlas_pack::{
    build_shard_band_tasks, run_shard_band_tasks_parallel, should_parallel_pack,
};
use super::mipmap::{blit_atlas_cell_into_page, downsample_mip_level};
use super::{
    ATLAS_MAX_ARRAY_LAYERS, ATLAS_PAGE_CAP, ATLAS_SHARD_MAX_BYTES, AtlasFrame, AtlasLayout,
    AtlasShardSpec, BillboardInstance, ShardedAtlasLayout, ShardedAtlasPlacement, atlas_layout,
    fit_frame_size_to_cell_limit, frame_cell_size, sharded_atlas_layout_with_limits,
};
use crate::gpu_buf::{GpuUploadCtx, clamp_extent_to_limits, clamp_rgba_image_to_limit};
use crate::vertex::VertexLayout;
use mandrake_tag::collection::{BitmapFrame, CollectionTag};
use std::borrow::Cow;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ATLAS_ID: AtomicU64 = AtomicU64::new(1);

fn next_atlas_id() -> u64 {
    NEXT_ATLAS_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug)]
pub struct AtlasBudget {
    pub max_dim: u32,
    pub max_shard_bytes: u64,
}

pub const BILLBOARD_INSTANCE_ATTRIBS: [wgpu::VertexAttribute; 10] = wgpu::vertex_attr_array![
    0 => Float32x3,
    1 => Uint32,
    2 => Float32x2,
    3 => Float32x2,
    4 => Float32x2,
    5 => Float32x4,
    6 => Float32x2,
    7 => Float32x4,
    8 => Float32x4,
    9 => Float32x4,
];

impl VertexLayout for BillboardInstance {
    fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: core::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &BILLBOARD_INSTANCE_ATTRIBS,
        }
    }
}

pub(super) struct OwnedTextureGuard(pub(super) wgpu::Texture);

impl Drop for OwnedTextureGuard {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

#[derive(Clone)]
pub struct AtlasShard {
    pub texture: wgpu::Texture,
    _texture_guard: std::sync::Arc<OwnedTextureGuard>,
    pub view: wgpu::TextureView,
    pub bind_group: wgpu::BindGroup,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
}

impl AtlasShard {
    pub fn spec(&self) -> AtlasShardSpec {
        AtlasShardSpec {
            width: self.width,
            height: self.height,
            layers: self.layers,
        }
    }

    pub fn estimated_bytes(&self) -> u64 {
        self.spec().estimated_bytes()
    }
}

#[derive(Clone, Copy, Debug)]
struct AtlasAppendCursor {
    shard: usize,
    layer: u32,
    x: u32,
    y: u32,
    row_h: u32,
}

pub struct TextureAtlas {
    pub id: u64,
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    pub bind_group: wgpu::BindGroup,
    pub shards: Vec<AtlasShard>,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub frames: Vec<AtlasFrame>,
    append_cursor: Option<AtlasAppendCursor>,
    streaming_cursor: Option<AtlasAppendCursor>,
}

#[derive(Clone, Debug)]
pub struct PreparedAtlasCell {
    pub orig_w: u32,
    pub orig_h: u32,
    pub frame_w: u32,
    pub frame_h: u32,
    pub cell_w: u32,
    pub cell_h: u32,
    pub cell_rgba: Vec<u8>,
}

impl PreparedAtlasCell {
    pub fn scale_offset(&self, offset_x: i16, offset_y: i16) -> (i16, i16) {
        (
            scale_offset_i16(offset_x, self.orig_w, self.frame_w),
            scale_offset_i16(offset_y, self.orig_h, self.frame_h),
        )
    }
}

pub fn atlas_max_cell_dim(device: &wgpu::Device) -> u32 {
    atlas_max_dim(device)
}

pub fn build_atlas_cell_rgba(img: &image::RgbaImage, max_dim: u32) -> PreparedAtlasCell {
    let orig_w = img.width().max(1);
    let orig_h = img.height().max(1);
    let limit = max_dim.max(1);
    let (frame_w, frame_h) = fit_frame_size_to_cell_limit(orig_w, orig_h, limit);
    let fitted_owned;
    let fitted = if (frame_w, frame_h) != (orig_w, orig_h) {
        fitted_owned = downsample_mip_level(img, frame_w, frame_h);
        &fitted_owned
    } else {
        img
    };
    let (cell_w, cell_h) = frame_cell_size(frame_w, frame_h);
    let mut cell_rgba = vec![0u8; (cell_w as usize) * (cell_h as usize) * 4];
    let mut col_scratch = Vec::new();
    blit_atlas_cell_into_page(&mut cell_rgba, cell_w, 0, 0, 0, fitted, &mut col_scratch);
    PreparedAtlasCell {
        orig_w,
        orig_h,
        frame_w,
        frame_h,
        cell_w,
        cell_h,
        cell_rgba,
    }
}

impl TextureAtlas {
    pub fn frame(&self, index: usize) -> Option<&AtlasFrame> {
        self.frames.get(index)
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn shard_count(&self) -> usize {
        self.shards.len()
    }

    pub fn shard_bind_group(&self, shard: u32) -> &wgpu::BindGroup {
        self.shards
            .get(shard as usize)
            .map_or(&self.bind_group, |s| &s.bind_group)
    }

    pub fn shard_view(&self, shard: u32) -> &wgpu::TextureView {
        self.shards
            .get(shard as usize)
            .map_or(&self.view, |s| &s.view)
    }

    pub fn total_estimated_bytes(&self) -> u64 {
        self.shards.iter().map(AtlasShard::estimated_bytes).sum()
    }

    pub fn create_instance(
        &self,
        frame_index: usize,
        position: [f32; 3],
        world_scale: f32,
    ) -> Option<BillboardInstance> {
        self.create_instance_with_flip(frame_index, position, world_scale, false)
    }

    pub fn create_instance_with_world_size(
        &self,
        frame_index: usize,
        position: [f32; 3],
        size: [f32; 2],
        flip_x: bool,
    ) -> Option<BillboardInstance> {
        let frame = self.frame(frame_index)?;
        Some(BillboardInstance::from_atlas_frame(
            frame, position, size, flip_x,
        ))
    }

    pub fn create_instance_with_flip(
        &self,
        frame_index: usize,
        position: [f32; 3],
        world_scale: f32,
        flip_x: bool,
    ) -> Option<BillboardInstance> {
        let frame = self.frame(frame_index)?;
        let size = [
            (frame.width as f32 / 100.0) * world_scale,
            (frame.height as f32 / 100.0) * world_scale,
        ];
        Some(BillboardInstance::from_atlas_frame(
            frame, position, size, flip_x,
        ))
    }

    pub fn replace_frames_from_cell(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        cell: &PreparedAtlasCell,
        targets: &[(usize, (i16, i16))],
    ) -> usize {
        if targets.is_empty()
            || cell.cell_w == 0
            || cell.cell_h == 0
            || cell.cell_rgba.len() != (cell.cell_w as usize) * (cell.cell_h as usize) * 4
        {
            return 0;
        }
        let max_dim = atlas_max_dim(device);
        let max_layers = atlas_max_layers(device);
        let (cw, ch) = (cell.cell_w, cell.cell_h);
        if cw > max_dim || ch > max_dim {
            return 0;
        }

        let placed = if let Some(mut c) = self.streaming_cursor {
            let spec = self.shards[c.shard].spec();
            if c.x > 0 && c.x.saturating_add(cw) > spec.width {
                c.x = 0;
                c.y = c.y.saturating_add(c.row_h);
                c.row_h = 0;
            }
            if c.y.saturating_add(ch) > spec.height {
                c.layer = c.layer.saturating_add(1);
                c.x = 0;
                c.y = 0;
                c.row_h = 0;
            }
            if c.layer < spec.layers && cw <= spec.width && ch <= spec.height {
                let pos = (c.shard, c.layer, c.x, c.y, spec);
                c.x = c.x.saturating_add(cw);
                c.row_h = c.row_h.max(ch);
                self.streaming_cursor = Some(c);
                Some(pos)
            } else {
                None
            }
        } else {
            None
        };

        let (shard_idx, layer, px, py, spec) = match placed {
            Some(p) => p,
            None => {
                const STREAMING_SHARD_TARGET_BYTES: u64 = 64 * 1024 * 1024;
                let base_dim = 2048u32.min(max_dim);
                let shard_w = base_dim.max(cw).min(max_dim);
                let shard_h = base_dim.max(ch).min(max_dim);
                let layer_bytes = u64::from(shard_w)
                    .saturating_mul(u64::from(shard_h))
                    .saturating_mul(4);
                let layers = (STREAMING_SHARD_TARGET_BYTES / layer_bytes.max(1))
                    .clamp(1, u64::from(max_layers.min(8))) as u32;
                let spec = AtlasShardSpec {
                    width: shard_w,
                    height: shard_h,
                    layers,
                };
                let new_shard_idx = self.shards.len();
                let texture = create_atlas_texture(
                    device,
                    new_shard_idx,
                    spec.width,
                    spec.height,
                    spec.layers,
                );
                let shard = atlas_shard_from_texture(device, layout, &self.sampler, texture, spec);
                self.shards.push(shard);
                self.layers = self.layers.saturating_add(spec.layers);
                self.append_cursor = None;
                self.streaming_cursor = Some(AtlasAppendCursor {
                    shard: new_shard_idx,
                    layer: 0,
                    x: cw,
                    y: 0,
                    row_h: ch,
                });
                (new_shard_idx, 0, 0, 0, spec)
            }
        };

        let shard = &self.shards[shard_idx];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &shard.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: px,
                    y: py,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &cell.cell_rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(cw * 4),
                rows_per_image: Some(ch),
            },
            wgpu::Extent3d {
                width: cw,
                height: ch,
                depth_or_array_layers: 1,
            },
        );

        let (ux, uy) = (px + 1, py + 1);
        let uv_min = [
            ux as f32 / spec.width as f32,
            uy as f32 / spec.height as f32,
        ];
        let uv_max = [
            (ux + cell.frame_w) as f32 / spec.width as f32,
            (uy + cell.frame_h) as f32 / spec.height as f32,
        ];
        for &(frame_idx, (off_x, off_y)) in targets {
            if let Some(frame) = self.frames.get_mut(frame_idx) {
                let (scaled_ox, scaled_oy) = cell.scale_offset(off_x, off_y);
                frame.uv_min = uv_min;
                frame.uv_max = uv_max;
                frame.width = cell.frame_w;
                frame.height = cell.frame_h;
                frame.offset_x = scaled_ox;
                frame.offset_y = scaled_oy;
                frame.layer = layer;
                frame.shard = shard_idx as u32;
            }
        }
        cell.cell_rgba.len()
    }
}

pub fn frame_to_rgba_image(frame: &BitmapFrame, palette: &[[u8; 4]]) -> image::RgbaImage {
    let width = frame.width.max(1) as u32;
    let height = frame.height.max(1) as u32;
    let mut img = image::RgbaImage::new(width, height);
    let zero_rgba = if (frame.flags & 0x0006) == 0 {
        image::Rgba([0, 0, 0, 255])
    } else {
        image::Rgba([0, 0, 0, 0])
    };

    let pixels = &frame.pixels;
    for y in 0..height {
        for x in 0..width {
            let idx = (y * width + x) as usize;
            let palette_idx = if idx < pixels.len() { pixels[idx] } else { 0 };

            let rgba = if palette_idx == 0 {
                zero_rgba
            } else if let Some(col) = palette.get(palette_idx as usize) {
                image::Rgba([col[0], col[1], col[2], 255])
            } else {
                image::Rgba([palette_idx, palette_idx, palette_idx, 255])
            };

            img.put_pixel(x, y, rgba);
        }
    }

    img
}

#[cfg(target_arch = "wasm32")]
const WEB_UPLOAD_BYTES: usize = 16 << 20;

pub fn write_rgba8_rows(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    pixels: &[u8],
    width: u32,
    height: u32,
) {
    write_rgba8_rows_layer(queue, texture, 0, pixels, width, height);
}

pub fn write_rgba8_rows_layer(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    layer: u32,
    pixels: &[u8],
    width: u32,
    height: u32,
) {
    write_rgba8_rows_subrect(queue, texture, layer, 0, pixels, width, height);
}

#[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
fn write_rgba8_rows_subrect(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    layer: u32,
    y_offset: u32,
    pixels: &[u8],
    width: u32,
    height: u32,
) {
    if width == 0 || height == 0 {
        return;
    }
    let row = width as usize * 4;
    #[cfg(target_arch = "wasm32")]
    let strip = (WEB_UPLOAD_BYTES / row.max(1)).max(1) as u32;
    #[cfg(not(target_arch = "wasm32"))]
    let strip = height.max(1);
    let mut y = 0;
    while y < height {
        let rows = strip.min(height - y);
        let start = y as usize * row;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: y_offset + y,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &pixels[start..start + rows as usize * row],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        y += rows;
        #[cfg(target_arch = "wasm32")]
        queue.submit(std::iter::empty());
    }
}

pub fn create_texture_from_rgba(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    img: &image::RgbaImage,
    label: Option<&str>,
) -> (wgpu::Texture, wgpu::TextureView, wgpu::BindGroup) {
    let max_dim = device.limits().max_texture_dimension_2d.max(1);
    let fitted = clamp_rgba_image_to_limit(img, max_dim);
    if fitted.width() != img.width() || fitted.height() != img.height() {
        tracing::warn!(
            "Clamping sprite texture '{}' from {}x{} to {}x{} to fit max_texture_dimension_2d={}",
            label.unwrap_or("Sprite Texture"),
            img.width(),
            img.height(),
            fitted.width(),
            fitted.height(),
            max_dim,
        );
    }
    let width = fitted.width().max(1);
    let height = fitted.height().max(1);

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: label.or(Some("Sprite Texture")),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });

    if fitted.width() > 0 && fitted.height() > 0 {
        write_rgba8_rows(
            queue,
            &texture,
            fitted.as_raw(),
            fitted.width(),
            fitted.height(),
        );
    }

    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("Sprite Sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Sprite Texture Bind Group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });

    (texture, view, bind_group)
}

pub fn create_atlas_from_collection(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    collection: &CollectionTag,
) -> TextureAtlas {
    let mut images = Vec::with_capacity(collection.frames.len());
    let mut offsets = Vec::with_capacity(collection.frames.len());

    for frame in &collection.frames {
        let img = frame_to_rgba_image(frame, collection.palette());
        images.push(img);
        offsets.push((frame.offset_x, frame.offset_y));
    }

    create_atlas_from_images_with_offsets(device, queue, layout, &images, &offsets)
}

pub fn create_atlas_from_images(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    images: &[image::RgbaImage],
) -> TextureAtlas {
    let dummy_offsets = vec![(0i16, 0i16); images.len()];
    create_atlas_from_images_with_offsets(device, queue, layout, images, &dummy_offsets)
}

pub fn build_atlas_pages(
    images: &[image::RgbaImage],
    offsets: &[(i16, i16)],
    max_dim: u32,
) -> (Vec<image::RgbaImage>, Vec<AtlasFrame>) {
    let layout = atlas_layout(&atlas_cell_sizes(images), max_dim);
    if layout.width > max_dim || layout.height > max_dim {
        tracing::error!(
            "Sprite atlas {}x{}x{} px exceeds the device's {} px texture limit",
            layout.width,
            layout.height,
            layout.layers,
            max_dim
        );
    }
    let (atlas_w, atlas_h) = (layout.width, layout.height);
    let mut by_layer: Vec<Vec<usize>> = vec![Vec::new(); layout.layers as usize];
    for (idx, p) in layout.placements.iter().enumerate() {
        by_layer[p.layer as usize].push(idx);
    }
    let mut pages: Vec<image::RgbaImage> = (0..layout.layers)
        .map(|_| image::RgbaImage::new(atlas_w, atlas_h))
        .collect();
    pack_pages_into_buffers(&mut pages, atlas_w, atlas_h, images, &by_layer, |idx| {
        let p = layout.placements[idx];
        (p.x, p.y, p.width, p.height)
    });
    let frames = atlas_frames(images, offsets, &layout);
    (pages, frames)
}

pub(super) fn atlas_cell_sizes(images: &[image::RgbaImage]) -> Vec<(u32, u32)> {
    images
        .iter()
        .map(|i| frame_cell_size(i.width().max(1), i.height().max(1)))
        .collect()
}

fn atlas_frames(
    images: &[image::RgbaImage],
    offsets: &[(i16, i16)],
    layout: &AtlasLayout,
) -> Vec<AtlasFrame> {
    let (atlas_w, atlas_h) = (layout.width, layout.height);
    images
        .iter()
        .zip(layout.placements.iter())
        .enumerate()
        .map(|(idx, (img, p))| {
            let (x, y) = (p.x + 1, p.y + 1);
            let (w, h) = (img.width().max(1), img.height().max(1));
            let (off_x, off_y) = offsets.get(idx).copied().unwrap_or((0, 0));
            AtlasFrame {
                index: idx,
                uv_min: [x as f32 / atlas_w as f32, y as f32 / atlas_h as f32],
                uv_max: [
                    (x + w) as f32 / atlas_w as f32,
                    (y + h) as f32 / atlas_h as f32,
                ],
                width: w,
                height: h,
                offset_x: off_x,
                offset_y: off_y,
                layer: p.layer,
                shard: 0,
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasFrameRef {
    pub image_index: usize,
    pub offset_x: i16,
    pub offset_y: i16,
}

fn identity_frame_refs(image_count: usize, offsets: &[(i16, i16)]) -> Vec<AtlasFrameRef> {
    (0..image_count)
        .map(|image_index| {
            let (offset_x, offset_y) = offsets.get(image_index).copied().unwrap_or((0, 0));
            AtlasFrameRef {
                image_index,
                offset_x,
                offset_y,
            }
        })
        .collect()
}

pub(super) fn sharded_atlas_frames(
    images: &[image::RgbaImage],
    offsets: &[(i16, i16)],
    layout: &ShardedAtlasLayout,
) -> Vec<AtlasFrame> {
    let frame_refs = identity_frame_refs(images.len(), offsets);
    sharded_shared_atlas_frames(images, &frame_refs, layout)
}

pub(super) fn sharded_shared_atlas_frames(
    images: &[image::RgbaImage],
    frame_refs: &[AtlasFrameRef],
    layout: &ShardedAtlasLayout,
) -> Vec<AtlasFrame> {
    frame_refs
        .iter()
        .enumerate()
        .map(|(idx, fref)| {
            let img = &images[fref.image_index];
            let p = layout.placements[fref.image_index];
            let spec = layout.shards[p.shard as usize];
            let (atlas_w, atlas_h) = (spec.width, spec.height);
            let (x, y) = (p.x + 1, p.y + 1);
            let (w, h) = (img.width().max(1), img.height().max(1));
            AtlasFrame {
                index: idx,
                uv_min: [x as f32 / atlas_w as f32, y as f32 / atlas_h as f32],
                uv_max: [
                    (x + w) as f32 / atlas_w as f32,
                    (y + h) as f32 / atlas_h as f32,
                ],
                width: w,
                height: h,
                offset_x: fref.offset_x,
                offset_y: fref.offset_y,
                layer: p.layer,
                shard: p.shard,
            }
        })
        .collect()
}

const LARGE_TEXTURE_LOG_THRESHOLD_BYTES: u64 = 64 * 1024 * 1024;

fn atlas_max_dim(device: &wgpu::Device) -> u32 {
    device
        .limits()
        .max_texture_dimension_2d
        .min(wgpu::Limits::default().max_texture_dimension_2d)
}

fn atlas_max_layers(device: &wgpu::Device) -> u32 {
    device
        .limits()
        .max_texture_array_layers
        .clamp(1, ATLAS_MAX_ARRAY_LAYERS)
}

pub(super) fn scale_offset_i16(offset: i16, old_dim: u32, new_dim: u32) -> i16 {
    if old_dim == 0 || old_dim == new_dim {
        return offset;
    }
    let scaled = (f64::from(offset) * f64::from(new_dim) / f64::from(old_dim)).round();
    scaled.clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

pub(super) struct FittedAtlasInputs<'a> {
    pub images: Cow<'a, [image::RgbaImage]>,
    pub offsets: Cow<'a, [(i16, i16)]>,
}

pub(super) struct FittedSharedAtlasInputs<'a> {
    pub images: Cow<'a, [image::RgbaImage]>,
    pub frame_refs: Cow<'a, [AtlasFrameRef]>,
}

pub(super) fn fit_shared_atlas_images<'a>(
    images: &'a [image::RgbaImage],
    frame_refs: &'a [AtlasFrameRef],
    max_dim: u32,
) -> FittedSharedAtlasInputs<'a> {
    let limit = max_dim.max(1);
    let any_oversized = images.iter().any(|img| {
        let (cw, ch) = frame_cell_size(img.width().max(1), img.height().max(1));
        cw > limit || ch > limit
    });
    if !any_oversized {
        return FittedSharedAtlasInputs {
            images: Cow::Borrowed(images),
            frame_refs: Cow::Borrowed(frame_refs),
        };
    }
    let mut fitted_images = Vec::with_capacity(images.len());
    let mut dims = Vec::with_capacity(images.len());
    for (idx, img) in images.iter().enumerate() {
        let (w, h) = (img.width().max(1), img.height().max(1));
        let (dw, dh) = fit_frame_size_to_cell_limit(w, h, limit);
        dims.push(((w, h), (dw, dh)));
        if (dw, dh) != (w, h) {
            tracing::warn!(
                "Downscaling oversized atlas image {} from {}x{} to {}x{} to fit max_dim={}",
                idx,
                w,
                h,
                dw,
                dh,
                limit,
            );
            fitted_images.push(downsample_mip_level(img, dw, dh));
        } else {
            fitted_images.push(img.clone());
        }
    }
    let fitted_refs = frame_refs
        .iter()
        .map(|fref| {
            let ((w, h), (dw, dh)) = dims[fref.image_index];
            AtlasFrameRef {
                image_index: fref.image_index,
                offset_x: scale_offset_i16(fref.offset_x, w, dw),
                offset_y: scale_offset_i16(fref.offset_y, h, dh),
            }
        })
        .collect();
    FittedSharedAtlasInputs {
        images: Cow::Owned(fitted_images),
        frame_refs: Cow::Owned(fitted_refs),
    }
}

pub(super) fn fit_atlas_images<'a>(
    images: &'a [image::RgbaImage],
    offsets: &'a [(i16, i16)],
    max_dim: u32,
) -> FittedAtlasInputs<'a> {
    let limit = max_dim.max(1);
    let any_oversized = images.iter().any(|img| {
        let (cw, ch) = frame_cell_size(img.width().max(1), img.height().max(1));
        cw > limit || ch > limit
    });
    if !any_oversized {
        return FittedAtlasInputs {
            images: Cow::Borrowed(images),
            offsets: Cow::Borrowed(offsets),
        };
    }
    let frame_refs = identity_frame_refs(images.len(), offsets);
    let fitted = fit_shared_atlas_images(images, &frame_refs, max_dim);
    let fitted_offsets = fitted
        .frame_refs
        .iter()
        .take(offsets.len())
        .map(|fref| (fref.offset_x, fref.offset_y))
        .collect();
    FittedAtlasInputs {
        images: Cow::Owned(fitted.images.into_owned()),
        offsets: Cow::Owned(fitted_offsets),
    }
}

pub fn grow_atlas_from_images_with_offsets(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    old: &TextureAtlas,
    images: &[image::RgbaImage],
    offsets: &[(i16, i16)],
) -> TextureAtlas {
    grow_atlas_from_images_with_offsets_with_budget(
        device,
        queue,
        layout,
        old,
        images,
        offsets,
        AtlasBudget {
            max_dim: atlas_max_dim(device),
            max_shard_bytes: ATLAS_SHARD_MAX_BYTES,
        },
    )
}

pub fn grow_atlas_from_images_with_offsets_max_dim(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    old: &TextureAtlas,
    images: &[image::RgbaImage],
    offsets: &[(i16, i16)],
    max_dim: u32,
) -> TextureAtlas {
    grow_atlas_from_images_with_offsets_with_budget(
        device,
        queue,
        layout,
        old,
        images,
        offsets,
        AtlasBudget {
            max_dim,
            max_shard_bytes: ATLAS_SHARD_MAX_BYTES,
        },
    )
}

pub fn grow_atlas_from_images_with_offsets_with_budget(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    old: &TextureAtlas,
    images: &[image::RgbaImage],
    offsets: &[(i16, i16)],
    budget: AtlasBudget,
) -> TextureAtlas {
    let max_dim = budget
        .max_dim
        .min(device.limits().max_texture_dimension_2d)
        .max(1);
    let max_shard_bytes = budget.max_shard_bytes;
    let max_layers = atlas_max_layers(device);
    let fitted = fit_atlas_images(images, offsets, max_dim);
    let images = fitted.images.as_ref();
    let offsets = fitted.offsets.as_ref();

    let rebuild = || {
        create_atlas_from_images_with_offsets_with_budget(
            device,
            queue,
            layout,
            images,
            offsets,
            max_dim,
            max_shard_bytes,
        )
    };
    let kept = old.frames.len();
    let prefix = kept > 0
        && kept <= images.len()
        && !old.shards.is_empty()
        && old
            .frames
            .iter()
            .zip(images)
            .all(|(f, i)| (f.width, f.height) == (i.width().max(1), i.height().max(1)));
    if !prefix {
        return rebuild();
    }
    let sizes = atlas_cell_sizes(images);
    let old_specs: Vec<AtlasShardSpec> = old.shards.iter().map(AtlasShard::spec).collect();
    let Some(after) = grown_sharded_layout(
        &old_specs,
        &sizes,
        kept,
        max_dim,
        max_shard_bytes,
        max_layers,
    ) else {
        return rebuild();
    };

    let mut new_indices_per_shard: Vec<Vec<usize>> = vec![Vec::new(); after.shards.len()];
    for (offset, p) in after.placements[kept..].iter().enumerate() {
        new_indices_per_shard[p.shard as usize].push(kept + offset);
    }

    for (shard_idx, &spec) in after.shards.iter().enumerate() {
        if shard_idx < old.shards.len()
            && (!new_indices_per_shard[shard_idx].is_empty() || spec != old_specs[shard_idx])
            && !old.shards[shard_idx]
                .texture
                .usage()
                .contains(wgpu::TextureUsages::COPY_SRC)
        {
            return rebuild();
        }
    }

    let sampler = old.sampler.clone();
    let mut shards = Vec::with_capacity(after.shards.len());
    let mut upload_page: Option<image::RgbaImage> = None;
    let ctx = GpuUploadCtx::new(device, queue);

    for (shard_idx, &spec) in after.shards.iter().enumerate() {
        let new_indices = &new_indices_per_shard[shard_idx];
        if shard_idx < old.shards.len() {
            if new_indices.is_empty() && spec == old_specs[shard_idx] {
                shards.push(old.shards[shard_idx].clone());
                continue;
            }
            let old_shard = &old.shards[shard_idx];
            let texture =
                create_atlas_texture(device, shard_idx, spec.width, spec.height, spec.layers);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Atlas Shard Growth"),
            });
            encoder.copy_texture_to_texture(
                old_shard.texture.as_image_copy(),
                texture.as_image_copy(),
                wgpu::Extent3d {
                    width: old_shard.width,
                    height: old_shard.height,
                    depth_or_array_layers: old_shard.layers,
                },
            );
            queue.submit(std::iter::once(encoder.finish()));
            let mut cell_buf = Vec::new();
            let mut col_scratch = Vec::new();
            for &img_idx in new_indices {
                let p = after.placements[img_idx];
                let img = &images[img_idx];
                let (cw, ch) = frame_cell_size(img.width().max(1), img.height().max(1));
                cell_buf.clear();
                cell_buf.resize(cw as usize * ch as usize * 4, 0);
                blit_atlas_cell_into_page(&mut cell_buf, cw, 0, 0, 0, img, &mut col_scratch);
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: p.x,
                            y: p.y,
                            z: p.layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &cell_buf,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(cw * 4),
                        rows_per_image: Some(ch),
                    },
                    wgpu::Extent3d {
                        width: cw,
                        height: ch,
                        depth_or_array_layers: 1,
                    },
                );
            }
            if after.shards.len() > 1 || spec.estimated_bytes() > LARGE_TEXTURE_LOG_THRESHOLD_BYTES
            {
                queue.submit(std::iter::empty());
            }
            shards.push(atlas_shard_from_texture(
                device, layout, &sampler, texture, spec,
            ));
        } else {
            let shard = upload_atlas_shard(
                &ctx,
                layout,
                &sampler,
                AtlasShardUpload {
                    shard_idx,
                    spec,
                    images,
                    placements: &after.placements,
                    frame_indices: new_indices,
                    multi_shard: after.shards.len() > 1,
                },
                &mut upload_page,
            );
            shards.push(shard);
        }
    }

    let frames = sharded_atlas_frames(images, offsets, &after);
    let cursor = trailing_append_cursor(&after.shards, &after.placements);
    atlas_from_shards(sampler, shards, frames, cursor)
}

pub fn grow_atlas_append(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    old: Option<&TextureAtlas>,
    new_images: &[image::RgbaImage],
    new_offsets: &[(i16, i16)],
) -> TextureAtlas {
    grow_atlas_append_with_budget(
        device,
        queue,
        layout,
        old,
        new_images,
        new_offsets,
        AtlasBudget {
            max_dim: atlas_max_dim(device),
            max_shard_bytes: ATLAS_SHARD_MAX_BYTES,
        },
    )
}

pub fn grow_atlas_append_with_budget(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    old: Option<&TextureAtlas>,
    new_images: &[image::RgbaImage],
    new_offsets: &[(i16, i16)],
    budget: AtlasBudget,
) -> TextureAtlas {
    let max_shard_bytes = budget.max_shard_bytes;
    let Some(old) = old.filter(|a| !a.frames.is_empty() && !a.shards.is_empty()) else {
        return create_atlas_from_images_with_offsets_with_budget(
            device,
            queue,
            layout,
            new_images,
            new_offsets,
            budget.max_dim,
            max_shard_bytes,
        );
    };
    if new_images.is_empty() {
        return atlas_from_shards(
            old.sampler.clone(),
            old.shards.clone(),
            old.frames.clone(),
            old.append_cursor,
        );
    }

    let max_dim = budget
        .max_dim
        .min(device.limits().max_texture_dimension_2d)
        .max(1);
    let max_layers = atlas_max_layers(device);
    let fitted = fit_atlas_images(new_images, new_offsets, max_dim);
    let images = fitted.images.as_ref();
    let offsets = fitted.offsets.as_ref();
    let new_sizes = atlas_cell_sizes(images);

    let mut shard_specs: Vec<AtlasShardSpec> = old.shards.iter().map(AtlasShard::spec).collect();
    let old_shard_count = old.shards.len();
    let mut new_placements: Vec<ShardedAtlasPlacement> = Vec::with_capacity(new_sizes.len());

    let page_cap = ATLAS_PAGE_CAP.min(max_dim);
    let mut cursor = old.append_cursor.filter(|c| {
        c.shard < old_shard_count
            && shard_specs[c.shard].width <= page_cap
            && old.shards[c.shard]
                .texture
                .usage()
                .contains(wgpu::TextureUsages::COPY_SRC)
    });

    for (idx, &(w, h)) in new_sizes.iter().enumerate() {
        let placed_in_trailing = if let Some(c) = cursor.as_mut() {
            let shard_w = shard_specs[c.shard].width;
            let max_page_h = page_cap.max(shard_specs[c.shard].height);
            if w <= shard_w && h <= max_page_h {
                let mut x = c.x;
                let mut y = c.y;
                let mut row_h = c.row_h;
                let mut layer = c.layer;
                if x > 0 && x.saturating_add(w) > shard_w {
                    x = 0;
                    y = y.saturating_add(row_h);
                    row_h = 0;
                }
                if y > 0 && y.saturating_add(h) > max_page_h {
                    layer = layer.saturating_add(1);
                    x = 0;
                    y = 0;
                    row_h = 0;
                }
                let next_row_h = row_h.max(h);
                let next_h = shard_specs[c.shard]
                    .height
                    .max(y.saturating_add(next_row_h));
                let next_layers = shard_specs[c.shard].layers.max(layer.saturating_add(1));
                let next_spec = AtlasShardSpec {
                    width: shard_w,
                    height: next_h,
                    layers: next_layers,
                };
                if next_layers <= max_layers
                    && next_h <= max_dim
                    && next_spec.estimated_bytes() <= max_shard_bytes
                {
                    new_placements.push(ShardedAtlasPlacement {
                        shard: c.shard as u32,
                        layer,
                        x,
                        y,
                        width: w,
                        height: h,
                    });
                    c.layer = layer;
                    c.x = x.saturating_add(w);
                    c.y = y;
                    c.row_h = next_row_h;
                    shard_specs[c.shard] = next_spec;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        if !placed_in_trailing {
            let tail = sharded_atlas_layout_with_limits(
                &new_sizes[idx..],
                max_dim,
                max_shard_bytes,
                max_layers,
            );
            let base_shard = shard_specs.len();
            shard_specs.extend_from_slice(&tail.shards);
            for mut p in tail.placements {
                p.shard = p.shard.saturating_add(base_shard as u32);
                new_placements.push(p);
            }
            cursor = trailing_append_cursor(&shard_specs, &new_placements[idx..]);
            break;
        }
    }

    let mut new_indices_per_shard: Vec<Vec<usize>> = vec![Vec::new(); shard_specs.len()];
    for (offset, p) in new_placements.iter().enumerate() {
        new_indices_per_shard[p.shard as usize].push(offset);
    }

    let sampler = old.sampler.clone();
    let mut shards = Vec::with_capacity(shard_specs.len());
    let mut upload_page: Option<image::RgbaImage> = None;
    let ctx = GpuUploadCtx::new(device, queue);

    for (shard_idx, &spec) in shard_specs.iter().enumerate() {
        let new_indices = &new_indices_per_shard[shard_idx];
        if shard_idx < old_shard_count {
            let old_shard = &old.shards[shard_idx];
            if new_indices.is_empty() && spec == old_shard.spec() {
                shards.push(old_shard.clone());
                continue;
            }
            let texture =
                create_atlas_texture(device, shard_idx, spec.width, spec.height, spec.layers);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Atlas Shard Append Growth"),
            });
            encoder.copy_texture_to_texture(
                old_shard.texture.as_image_copy(),
                texture.as_image_copy(),
                wgpu::Extent3d {
                    width: old_shard.width,
                    height: old_shard.height,
                    depth_or_array_layers: old_shard.layers,
                },
            );
            queue.submit(std::iter::once(encoder.finish()));
            let mut cell_buf = Vec::new();
            let mut col_scratch = Vec::new();
            for &img_idx in new_indices {
                let p = new_placements[img_idx];
                let img = &images[img_idx];
                let (cw, ch) = frame_cell_size(img.width().max(1), img.height().max(1));
                cell_buf.clear();
                cell_buf.resize(cw as usize * ch as usize * 4, 0);
                blit_atlas_cell_into_page(&mut cell_buf, cw, 0, 0, 0, img, &mut col_scratch);
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: p.x,
                            y: p.y,
                            z: p.layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &cell_buf,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(cw * 4),
                        rows_per_image: Some(ch),
                    },
                    wgpu::Extent3d {
                        width: cw,
                        height: ch,
                        depth_or_array_layers: 1,
                    },
                );
            }
            if shard_specs.len() > 1 || spec.estimated_bytes() > LARGE_TEXTURE_LOG_THRESHOLD_BYTES {
                queue.submit(std::iter::empty());
            }
            shards.push(atlas_shard_from_texture(
                device, layout, &sampler, texture, spec,
            ));
        } else {
            let shard = upload_atlas_shard(
                &ctx,
                layout,
                &sampler,
                AtlasShardUpload {
                    shard_idx,
                    spec,
                    images,
                    placements: &new_placements,
                    frame_indices: new_indices,
                    multi_shard: shard_specs.len() > 1,
                },
                &mut upload_page,
            );
            shards.push(shard);
        }
    }

    let kept = old.frames.len();
    let mut frames = Vec::with_capacity(kept + images.len());
    for mut frame in old.frames.iter().cloned() {
        let shard_idx = frame.shard as usize;
        if shard_idx < old_shard_count {
            let old_h = old.shards[shard_idx].height;
            let new_h = shard_specs[shard_idx].height;
            if new_h != old_h {
                let y = (frame.uv_min[1] * old_h as f32).round() as u32;
                frame.uv_min[1] = y as f32 / new_h as f32;
                frame.uv_max[1] = (y + frame.height) as f32 / new_h as f32;
            }
        }
        frames.push(frame);
    }
    for (offset, (img, p)) in images.iter().zip(new_placements.iter()).enumerate() {
        let spec = shard_specs[p.shard as usize];
        let (atlas_w, atlas_h) = (spec.width, spec.height);
        let (x, y) = (p.x + 1, p.y + 1);
        let (w, h) = (img.width().max(1), img.height().max(1));
        let (off_x, off_y) = offsets.get(offset).copied().unwrap_or((0, 0));
        frames.push(AtlasFrame {
            index: kept + offset,
            uv_min: [x as f32 / atlas_w as f32, y as f32 / atlas_h as f32],
            uv_max: [
                (x + w) as f32 / atlas_w as f32,
                (y + h) as f32 / atlas_h as f32,
            ],
            width: w,
            height: h,
            offset_x: off_x,
            offset_y: off_y,
            layer: p.layer,
            shard: p.shard,
        });
    }

    atlas_from_shards(sampler, shards, frames, cursor)
}

fn trailing_append_cursor(
    shards: &[AtlasShardSpec],
    placements: &[ShardedAtlasPlacement],
) -> Option<AtlasAppendCursor> {
    let shard = shards.len().checked_sub(1)?;
    let spec = shards[shard];
    let last_layer = spec.layers.checked_sub(1)?;
    let mut max_y = 0u32;
    let mut found = false;
    for p in placements {
        if p.shard as usize == shard && p.layer == last_layer && (!found || p.y > max_y) {
            max_y = p.y;
            found = true;
        }
    }
    if !found {
        return Some(AtlasAppendCursor {
            shard,
            layer: last_layer,
            x: 0,
            y: 0,
            row_h: 0,
        });
    }
    let mut x_end = 0u32;
    let mut row_h = 0u32;
    for p in placements {
        if p.shard as usize == shard && p.layer == last_layer && p.y == max_y {
            x_end = x_end.max(p.x.saturating_add(p.width));
            row_h = row_h.max(p.height);
        }
    }
    Some(AtlasAppendCursor {
        shard,
        layer: last_layer,
        x: x_end,
        y: max_y,
        row_h,
    })
}

#[cfg(test)]
pub(super) fn grown_layout(
    old_size: (u32, u32, u32),
    sizes: &[(u32, u32)],
    kept: usize,
    max_dim: u32,
) -> Option<AtlasLayout> {
    let before = atlas_layout(&sizes[..kept], max_dim);
    let after = atlas_layout(sizes, max_dim);
    let same = (before.width, before.height, before.layers) == old_size
        && after.width == before.width
        && after.height >= before.height
        && after.layers >= before.layers
        && after.width <= max_dim
        && after.height <= max_dim
        && after.placements[..kept] == before.placements[..];
    same.then_some(after)
}

pub(super) fn grown_sharded_layout(
    old_shards: &[AtlasShardSpec],
    sizes: &[(u32, u32)],
    kept: usize,
    max_dim: u32,
    max_shard_bytes: u64,
    max_layers: u32,
) -> Option<ShardedAtlasLayout> {
    let before =
        sharded_atlas_layout_with_limits(&sizes[..kept], max_dim, max_shard_bytes, max_layers);
    let after = sharded_atlas_layout_with_limits(sizes, max_dim, max_shard_bytes, max_layers);
    let valid_shards = before.shards == old_shards
        && after.shards.len() >= before.shards.len()
        && after.placements[..kept] == before.placements[..kept]
        && before
            .shards
            .iter()
            .zip(&after.shards)
            .all(|(b, a)| a.width == b.width && a.height >= b.height && a.layers >= b.layers)
        && after
            .shards
            .iter()
            .all(|a| a.width <= max_dim && a.height <= max_dim && a.layers <= max_layers);
    valid_shards.then_some(after)
}

fn create_atlas_texture(
    device: &wgpu::Device,
    shard_index: usize,
    width: u32,
    height: u32,
    layers: u32,
) -> wgpu::Texture {
    let (w, h, l) = clamp_extent_to_limits(&device.limits(), width, height, layers);
    let est_bytes = u64::from(w)
        .saturating_mul(u64::from(h))
        .saturating_mul(u64::from(l))
        .saturating_mul(4);
    let label = format!("Atlas Sprite Texture (shard {shard_index})");
    if est_bytes > LARGE_TEXTURE_LOG_THRESHOLD_BYTES {
        tracing::info!(
            "Allocating large GPU texture '{}': {}x{}x{}, mips=1, format=Rgba8Unorm, est={:.1} MiB",
            label,
            w,
            h,
            l,
            est_bytes as f64 / (1024.0 * 1024.0),
        );
    }
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&label),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: l,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn create_atlas_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("Atlas Sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    })
}

fn atlas_shard_from_texture(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    texture: wgpu::Texture,
    spec: AtlasShardSpec,
) -> AtlasShard {
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Atlas Bind Group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    #[allow(clippy::arc_with_non_send_sync)]
    let texture_guard = std::sync::Arc::new(OwnedTextureGuard(texture.clone()));
    AtlasShard {
        texture,
        _texture_guard: texture_guard,
        view,
        bind_group,
        width: spec.width.max(1),
        height: spec.height.max(1),
        layers: spec.layers.max(1),
    }
}

fn atlas_from_shards(
    sampler: wgpu::Sampler,
    shards: Vec<AtlasShard>,
    frames: Vec<AtlasFrame>,
    append_cursor: Option<AtlasAppendCursor>,
) -> TextureAtlas {
    let first = &shards[0];
    let total_layers: u32 = shards.iter().map(|s| s.layers).sum();
    TextureAtlas {
        id: next_atlas_id(),
        texture: first.texture.clone(),
        view: first.view.clone(),
        sampler,
        bind_group: first.bind_group.clone(),
        width: first.width,
        height: first.height,
        layers: total_layers.max(1),
        shards,
        frames,
        append_cursor,
        streaming_cursor: None,
    }
}

struct AtlasShardUpload<'a> {
    shard_idx: usize,
    spec: AtlasShardSpec,
    images: &'a [image::RgbaImage],
    placements: &'a [ShardedAtlasPlacement],
    frame_indices: &'a [usize],
    multi_shard: bool,
}

fn upload_atlas_shard(
    ctx: &GpuUploadCtx<'_>,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    req: AtlasShardUpload<'_>,
    scratch_page: &mut Option<image::RgbaImage>,
) -> AtlasShard {
    let spec = req.spec;
    let texture = create_atlas_texture(
        ctx.device,
        req.shard_idx,
        spec.width,
        spec.height,
        spec.layers,
    );
    let mut by_layer: Vec<Vec<usize>> = vec![Vec::new(); spec.layers as usize];
    for &idx in req.frame_indices {
        by_layer[req.placements[idx].layer as usize].push(idx);
    }

    let placement_of = |idx: usize| {
        let p = req.placements[idx];
        (p.x, p.y, p.width, p.height)
    };

    #[cfg(not(target_arch = "wasm32"))]
    let used_parallel = {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        if threads > 1 && should_parallel_pack(req.frame_indices, &placement_of) {
            let tasks = build_shard_band_tasks(&by_layer, spec.height, threads, &placement_of);
            if tasks.len() > 1 {
                let upload_lock = Mutex::new(());
                run_shard_band_tasks_parallel(
                    &tasks,
                    spec.width,
                    req.images,
                    threads,
                    &placement_of,
                    &|layer, y0, height, band| {
                        let _guard = upload_lock.lock().unwrap_or_else(|e| e.into_inner());
                        write_rgba8_rows_subrect(
                            ctx.queue, &texture, layer, y0, band, spec.width, height,
                        );
                    },
                );
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    #[cfg(target_arch = "wasm32")]
    let used_parallel = false;

    if !used_parallel {
        let (page, mut needs_zero) = match scratch_page {
            Some(buf) if buf.width() == spec.width && buf.height() == spec.height => (buf, true),
            slot => (
                slot.insert(image::RgbaImage::new(spec.width, spec.height)),
                false,
            ),
        };
        let mut col_scratch = Vec::new();
        for (layer, layer_indices) in by_layer.iter().enumerate() {
            if needs_zero {
                page.as_mut().fill(0);
            }
            for &idx in layer_indices {
                let (px, py, _, _) = placement_of(idx);
                blit_atlas_cell_into_page(
                    page.as_mut(),
                    spec.width,
                    0,
                    px,
                    py,
                    &req.images[idx],
                    &mut col_scratch,
                );
            }
            needs_zero = true;
            write_rgba8_rows_layer(
                ctx.queue,
                &texture,
                layer as u32,
                page.as_raw(),
                spec.width,
                spec.height,
            );
        }
    }
    if req.multi_shard || spec.estimated_bytes() > LARGE_TEXTURE_LOG_THRESHOLD_BYTES {
        ctx.queue.submit(std::iter::empty());
    }
    atlas_shard_from_texture(ctx.device, layout, sampler, texture, spec)
}

pub fn create_atlas_from_images_with_offsets(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    images: &[image::RgbaImage],
    offsets: &[(i16, i16)],
) -> TextureAtlas {
    create_atlas_from_images_with_offsets_with_budget(
        device,
        queue,
        layout,
        images,
        offsets,
        atlas_max_dim(device),
        ATLAS_SHARD_MAX_BYTES,
    )
}

pub fn create_atlas_from_images_with_offsets_max_dim(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    images: &[image::RgbaImage],
    offsets: &[(i16, i16)],
    max_dim: u32,
) -> TextureAtlas {
    create_atlas_from_images_with_offsets_with_budget(
        device,
        queue,
        layout,
        images,
        offsets,
        max_dim,
        ATLAS_SHARD_MAX_BYTES,
    )
}

fn empty_texture_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
) -> TextureAtlas {
    let img = image::RgbaImage::new(1, 1);
    let (texture, view, bind_group) =
        create_texture_from_rgba(device, queue, layout, &img, Some("Empty Atlas"));
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
    #[allow(clippy::arc_with_non_send_sync)]
    let texture_guard = std::sync::Arc::new(OwnedTextureGuard(texture.clone()));
    let shard = AtlasShard {
        texture: texture.clone(),
        _texture_guard: texture_guard,
        view: view.clone(),
        bind_group: bind_group.clone(),
        width: 1,
        height: 1,
        layers: 1,
    };
    TextureAtlas {
        id: next_atlas_id(),
        texture,
        view,
        sampler,
        bind_group,
        shards: vec![shard],
        width: 1,
        height: 1,
        layers: 1,
        frames: Vec::new(),
        append_cursor: None,
        streaming_cursor: None,
    }
}

#[derive(Clone, Copy)]
struct AtlasPackLimits {
    max_dim: u32,
    max_shard_bytes: u64,
    max_layers: u32,
}

fn pack_and_upload_sharded_images(
    ctx: &GpuUploadCtx<'_>,
    layout: &wgpu::BindGroupLayout,
    images: &[image::RgbaImage],
    limits: AtlasPackLimits,
    on_progress: &mut dyn FnMut(usize, usize),
) -> (wgpu::Sampler, Vec<AtlasShard>, ShardedAtlasLayout) {
    let sharded = sharded_atlas_layout_with_limits(
        &atlas_cell_sizes(images),
        limits.max_dim,
        limits.max_shard_bytes,
        limits.max_layers,
    );

    let mut per_shard: Vec<Vec<usize>> = vec![Vec::new(); sharded.shards.len()];
    for (idx, p) in sharded.placements.iter().enumerate() {
        per_shard[p.shard as usize].push(idx);
    }

    let sampler = create_atlas_sampler(ctx.device);
    let total_shards = sharded.shards.len();
    on_progress(0, total_shards);
    let mut shards = Vec::with_capacity(total_shards);
    let mut scratch_page: Option<image::RgbaImage> = None;
    let multi_shard = total_shards > 1;
    for (shard_idx, &spec) in sharded.shards.iter().enumerate() {
        shards.push(upload_atlas_shard(
            ctx,
            layout,
            &sampler,
            AtlasShardUpload {
                shard_idx,
                spec,
                images,
                placements: &sharded.placements,
                frame_indices: &per_shard[shard_idx],
                multi_shard,
            },
            &mut scratch_page,
        ));
        on_progress(shard_idx + 1, total_shards);
    }
    (sampler, shards, sharded)
}

pub fn create_atlas_from_images_with_offsets_with_budget(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    images: &[image::RgbaImage],
    offsets: &[(i16, i16)],
    max_dim: u32,
    max_shard_bytes: u64,
) -> TextureAtlas {
    if images.is_empty() {
        return empty_texture_atlas(device, queue, layout);
    }
    let frame_refs = identity_frame_refs(images.len(), offsets);
    create_atlas_from_shared_images_with_budget(
        device,
        queue,
        layout,
        images,
        &frame_refs,
        max_dim,
        max_shard_bytes,
    )
}

pub fn create_atlas_from_shared_images(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    images: &[image::RgbaImage],
    frame_refs: &[AtlasFrameRef],
) -> TextureAtlas {
    create_atlas_from_shared_images_with_progress(
        device,
        queue,
        layout,
        images,
        frame_refs,
        &mut |_, _| {},
    )
}

pub fn create_atlas_from_shared_images_with_progress(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    images: &[image::RgbaImage],
    frame_refs: &[AtlasFrameRef],
    on_progress: &mut dyn FnMut(usize, usize),
) -> TextureAtlas {
    let ctx = GpuUploadCtx::new(device, queue);
    create_atlas_from_shared_images_with_budget_and_progress(
        &ctx,
        layout,
        images,
        frame_refs,
        AtlasBudget {
            max_dim: atlas_max_dim(device),
            max_shard_bytes: ATLAS_SHARD_MAX_BYTES,
        },
        on_progress,
    )
}

pub fn create_atlas_from_shared_images_with_budget(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    images: &[image::RgbaImage],
    frame_refs: &[AtlasFrameRef],
    max_dim: u32,
    max_shard_bytes: u64,
) -> TextureAtlas {
    let ctx = GpuUploadCtx::new(device, queue);
    create_atlas_from_shared_images_with_budget_and_progress(
        &ctx,
        layout,
        images,
        frame_refs,
        AtlasBudget {
            max_dim,
            max_shard_bytes,
        },
        &mut |_, _| {},
    )
}

fn create_atlas_from_shared_images_with_budget_and_progress(
    ctx: &GpuUploadCtx<'_>,
    layout: &wgpu::BindGroupLayout,
    images: &[image::RgbaImage],
    frame_refs: &[AtlasFrameRef],
    budget: AtlasBudget,
    on_progress: &mut dyn FnMut(usize, usize),
) -> TextureAtlas {
    if images.is_empty() || frame_refs.is_empty() {
        return empty_texture_atlas(ctx.device, ctx.queue, layout);
    }

    let max_dim = budget
        .max_dim
        .min(ctx.device.limits().max_texture_dimension_2d)
        .max(1);
    let max_layers = atlas_max_layers(ctx.device);
    let fitted = fit_shared_atlas_images(images, frame_refs, max_dim);
    let images = fitted.images.as_ref();
    let frame_refs = fitted.frame_refs.as_ref();

    let (sampler, shards, sharded) = pack_and_upload_sharded_images(
        ctx,
        layout,
        images,
        AtlasPackLimits {
            max_dim,
            max_shard_bytes: budget.max_shard_bytes,
            max_layers,
        },
        on_progress,
    );

    let frames = sharded_shared_atlas_frames(images, frame_refs, &sharded);
    let cursor = trailing_append_cursor(&sharded.shards, &sharded.placements);
    let atlas = atlas_from_shards(sampler, shards, frames, cursor);
    if atlas.shards.len() > 1 {
        tracing::info!(
            "Packed sprite atlas across {} shards ({} total layers, {} unique images, {} frames, est={:.1} MiB total)",
            atlas.shards.len(),
            atlas.layers,
            images.len(),
            atlas.frames.len(),
            atlas.total_estimated_bytes() as f64 / (1024.0 * 1024.0),
        );
    }
    atlas
}
