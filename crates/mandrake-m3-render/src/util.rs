use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};

pub(crate) fn normalize_vec3(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if len_sq.is_finite() && len_sq > 1e-12 {
        let inv = 1.0 / len_sq.sqrt();
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        fallback
    }
}

pub(crate) fn normalize_vec2(v: [f32; 2], fallback: [f32; 2]) -> [f32; 2] {
    let len_sq = v[0] * v[0] + v[1] * v[1];
    if len_sq.is_finite() && len_sq > 1e-12 {
        let inv = 1.0 / len_sq.sqrt();
        [v[0] * inv, v[1] * inv]
    } else {
        fallback
    }
}

pub(crate) fn checked_rgba_len(w: u32, h: u32) -> Option<usize> {
    usize::try_from(w)
        .ok()?
        .checked_mul(usize::try_from(h).ok()?)?
        .checked_mul(4)
}

pub(crate) fn validate_rgba_texture(device: &wgpu::Device, w: u32, h: u32, rgba: &[u8]) -> bool {
    let max_dim = device.limits().max_texture_dimension_2d;
    if w == 0 || h == 0 || w > max_dim || h > max_dim {
        return false;
    }
    checked_rgba_len(w, h).is_some_and(|expected| rgba.len() == expected)
}

pub(crate) fn upload_rgba_texture_array(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    layers: &[(u32, u32, Vec<u8>)],
) -> Option<(wgpu::Texture, u32)> {
    if layers.is_empty() {
        return None;
    }
    let limits = device.limits();
    let max_dim = limits.max_texture_dimension_2d;
    let max_layers = limits.max_texture_array_layers as usize;
    if layers.len() > max_layers {
        return None;
    }

    let mut max_w = 0u32;
    let mut max_h = 0u32;
    for (w, h, rgba) in layers {
        if *w == 0 || *h == 0 || *w > max_dim || *h > max_dim {
            return None;
        }
        let expected = checked_rgba_len(*w, *h)?;
        if rgba.len() != expected {
            return None;
        }
        max_w = max_w.max(*w);
        max_h = max_h.max(*h);
    }
    let layer_count = u32::try_from(layers.len()).ok()?;
    let bytes_per_row = max_w.checked_mul(4)?;

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: max_w,
            height: max_h,
            depth_or_array_layers: layer_count,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });

    for (idx, (w, h, rgba)) in layers.iter().enumerate() {
        let pixels: Cow<'_, [u8]> = if (*w, *h) == (max_w, max_h) {
            Cow::Borrowed(rgba.as_slice())
        } else {
            let img = image::RgbaImage::from_raw(*w, *h, rgba.clone())?;
            Cow::Owned(
                image::imageops::resize(&img, max_w, max_h, image::imageops::FilterType::Triangle)
                    .into_raw(),
            )
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: idx as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(max_h),
            },
            wgpu::Extent3d {
                width: max_w,
                height: max_h,
                depth_or_array_layers: 1,
            },
        );
    }

    Some((texture, layer_count))
}

pub(crate) fn push_terrain_decal_quads<V: Copy>(
    vertices: &mut Vec<V>,
    col0: i32,
    col1: i32,
    row0: i32,
    row1: i32,
    mut make_vertex: impl FnMut(i32, i32) -> V,
) {
    for row in row0..row1 {
        for col in col0..col1 {
            let v00 = make_vertex(col, row);
            let v10 = make_vertex(col + 1, row);
            let v11 = make_vertex(col + 1, row + 1);
            let v01 = make_vertex(col, row + 1);
            if ((col ^ row) & 1) != 0 {
                vertices.extend_from_slice(&[v01, v00, v10, v01, v10, v11]);
            } else {
                vertices.extend_from_slice(&[v00, v01, v11, v00, v11, v10]);
            }
        }
    }
}

pub(crate) struct DynamicVertexBuffer<V: Pod + Zeroable> {
    pub(crate) scratch: Vec<V>,
    pub(crate) buffer: Option<wgpu::Buffer>,
    capacity: usize,
    pub(crate) count: u32,
}

impl<V: Pod + Zeroable> DynamicVertexBuffer<V> {
    pub(crate) fn new() -> Self {
        Self {
            scratch: Vec::new(),
            buffer: None,
            capacity: 0,
            count: 0,
        }
    }

    pub(crate) fn upload_scratch(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        min_capacity: usize,
    ) {
        self.count = u32::try_from(self.scratch.len()).unwrap_or(u32::MAX);
        if self.scratch.is_empty() {
            return;
        }
        let vertex_size = std::mem::size_of::<V>();
        if self.scratch.len() > self.capacity {
            let cap = self.scratch.len().next_power_of_two().max(min_capacity);
            let Some(byte_size) = cap.checked_mul(vertex_size) else {
                self.count = 0;
                return;
            };
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: byte_size as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.capacity = cap;
        }
        if let Some(buf) = &self.buffer {
            let bytes = bytemuck::cast_slice(&self.scratch);
            if bytes.len() as u64 <= buf.size() {
                queue.write_buffer(buf, 0, bytes);
            }
        }
    }
}
