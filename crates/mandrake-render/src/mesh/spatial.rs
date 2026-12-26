use super::{TerrainMesh, ripple};
use crate::vertex::TerrainVertex;
use wgpu::util::DeviceExt;

pub const TERRAIN_SHADOW_CHUNK_CELLS: f32 = 16.0;
const MAX_SPATIAL_GRID_DIM: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainSpatialChunk {
    pub index_start: u32,
    pub index_count: u32,
    pub min_x: f32,
    pub max_x: f32,
    pub min_y: f32,
    pub max_y: f32,
    pub min_z: f32,
    pub max_z: f32,
}

impl TerrainSpatialChunk {
    #[inline]
    pub fn intersects_xz_box(&self, min_x: f32, max_x: f32, min_z: f32, max_z: f32) -> bool {
        self.max_x >= min_x && self.min_x <= max_x && self.max_z >= min_z && self.min_z <= max_z
    }

    #[inline]
    pub fn intersects_light_xz(&self, origin: [f32; 3], radius: f32) -> bool {
        self.intersects_xz_box(
            origin[0] - radius,
            origin[0] + radius,
            origin[2] - radius,
            origin[2] + radius,
        )
    }

    #[inline]
    pub fn intersects_point_shadow_face(
        &self,
        origin: [f32; 3],
        face: usize,
        z_near: f32,
        z_far: f32,
        tan_half_x: f32,
    ) -> bool {
        let ox = origin[0];
        let oz = origin[2];
        match face {
            0 => {
                if self.max_x < ox + z_near || self.min_x > ox + z_far {
                    return false;
                }
                let max_fwd = (self.max_x - ox).min(z_far).max(0.0);
                let max_lat = max_fwd * tan_half_x;
                self.max_z >= oz - max_lat && self.min_z <= oz + max_lat
            }
            1 => {
                if self.min_x > ox - z_near || self.max_x < ox - z_far {
                    return false;
                }
                let max_fwd = (ox - self.min_x).min(z_far).max(0.0);
                let max_lat = max_fwd * tan_half_x;
                self.max_z >= oz - max_lat && self.min_z <= oz + max_lat
            }
            2 => {
                if self.max_z < oz + z_near || self.min_z > oz + z_far {
                    return false;
                }
                let max_fwd = (self.max_z - oz).min(z_far).max(0.0);
                let max_lat = max_fwd * tan_half_x;
                self.max_x >= ox - max_lat && self.min_x <= ox + max_lat
            }
            _ => {
                if self.min_z > oz - z_near || self.max_z < oz - z_far {
                    return false;
                }
                let max_fwd = (oz - self.min_z).min(z_far).max(0.0);
                let max_lat = max_fwd * tan_half_x;
                self.max_x >= ox - max_lat && self.min_x <= ox + max_lat
            }
        }
    }
}

pub fn partition_terrain_spatial_chunks(
    vertices: &[TerrainVertex],
    indices: &[u32],
    chunk_size: f32,
    pad_xz: [f32; 2],
) -> (Vec<u32>, Vec<TerrainSpatialChunk>) {
    let tri_count = indices.len() / 3;
    if tri_count == 0 || vertices.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let tris = indices.as_chunks::<3>().0;
    let mut mesh_min_x = f32::INFINITY;
    let mut mesh_max_x = f32::NEG_INFINITY;
    let mut mesh_min_y = f32::INFINITY;
    let mut mesh_max_y = f32::NEG_INFINITY;
    let mut mesh_min_z = f32::INFINITY;
    let mut mesh_max_z = f32::NEG_INFINITY;
    let vlen = vertices.len();
    for &[i0, i1, i2] in tris {
        for i in [i0 as usize, i1 as usize, i2 as usize] {
            if i < vlen {
                let p = vertices[i].position;
                mesh_min_x = mesh_min_x.min(p[0]);
                mesh_max_x = mesh_max_x.max(p[0]);
                mesh_min_y = mesh_min_y.min(p[1]);
                mesh_max_y = mesh_max_y.max(p[1]);
                mesh_min_z = mesh_min_z.min(p[2]);
                mesh_max_z = mesh_max_z.max(p[2]);
            }
        }
    }
    if !mesh_min_x.is_finite() || !mesh_min_y.is_finite() || !mesh_min_z.is_finite() {
        return (Vec::new(), Vec::new());
    }
    let base_step = chunk_size.max(1.0);
    let span_x = (mesh_max_x - mesh_min_x).max(0.0);
    let span_z = (mesh_max_z - mesh_min_z).max(0.0);
    let step_x = (span_x / MAX_SPATIAL_GRID_DIM as f32).max(base_step);
    let step_z = (span_z / MAX_SPATIAL_GRID_DIM as f32).max(base_step);
    let grid_w = (((span_x / step_x).floor() as usize) + 1).clamp(1, MAX_SPATIAL_GRID_DIM);
    let grid_h = (((span_z / step_z).floor() as usize) + 1).clamp(1, MAX_SPATIAL_GRID_DIM);
    let cell_count = grid_w * grid_h;

    if cell_count == 1 {
        let out_indices = indices[..tri_count * 3].to_vec();
        let chunk = TerrainSpatialChunk {
            index_start: 0,
            index_count: out_indices.len() as u32,
            min_x: mesh_min_x - pad_xz[0],
            max_x: mesh_max_x + pad_xz[0],
            min_y: mesh_min_y - 1.0,
            max_y: mesh_max_y + 1.0,
            min_z: mesh_min_z - pad_xz[1],
            max_z: mesh_max_z + pad_xz[1],
        };
        return (out_indices, vec![chunk]);
    }

    let inv_step_x = 1.0 / step_x;
    let inv_step_z = 1.0 / step_z;
    let mut counts = vec![0u32; cell_count];
    let mut bounds = vec![
        [
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ];
        cell_count
    ];
    let mut tri_cells = Vec::with_capacity(tri_count);

    for &[i0, i1, i2] in tris {
        let p0 = vertices
            .get(i0 as usize)
            .map_or([mesh_min_x, 0.0, mesh_min_z], |v| v.position);
        let p1 = vertices.get(i1 as usize).map_or(p0, |v| v.position);
        let p2 = vertices.get(i2 as usize).map_or(p0, |v| v.position);
        let cx = (p0[0] + p1[0] + p2[0]) * (1.0 / 3.0);
        let cz = (p0[2] + p1[2] + p2[2]) * (1.0 / 3.0);
        let gx = (((cx - mesh_min_x) * inv_step_x).floor().max(0.0) as usize).min(grid_w - 1);
        let gz = (((cz - mesh_min_z) * inv_step_z).floor().max(0.0) as usize).min(grid_h - 1);
        let cell = gz * grid_w + gx;
        tri_cells.push(cell as u16);
        counts[cell] += 1;
        let b = &mut bounds[cell];
        b[0] = b[0].min(p0[0]).min(p1[0]).min(p2[0]);
        b[1] = b[1].max(p0[0]).max(p1[0]).max(p2[0]);
        b[2] = b[2].min(p0[2]).min(p1[2]).min(p2[2]);
        b[3] = b[3].max(p0[2]).max(p1[2]).max(p2[2]);
        b[4] = b[4].min(p0[1]).min(p1[1]).min(p2[1]);
        b[5] = b[5].max(p0[1]).max(p1[1]).max(p2[1]);
    }

    let mut offsets = vec![0usize; cell_count];
    let mut chunks = Vec::new();
    let mut cursor = 0usize;
    for cell in 0..cell_count {
        let count = counts[cell];
        if count == 0 {
            continue;
        }
        offsets[cell] = cursor;
        let idx_count = count * 3;
        let b = bounds[cell];
        chunks.push(TerrainSpatialChunk {
            index_start: cursor as u32,
            index_count: idx_count,
            min_x: b[0] - pad_xz[0],
            max_x: b[1] + pad_xz[0],
            min_y: b[4] - 1.0,
            max_y: b[5] + 1.0,
            min_z: b[2] - pad_xz[1],
            max_z: b[3] + pad_xz[1],
        });
        cursor += idx_count as usize;
    }

    let mut out_indices = vec![0u32; tri_count * 3];
    for (tri, &cell) in tris.iter().zip(&tri_cells) {
        let dst = offsets[cell as usize];
        out_indices[dst] = tri[0];
        out_indices[dst + 1] = tri[1];
        out_indices[dst + 2] = tri[2];
        offsets[cell as usize] = dst + 3;
    }

    (out_indices, chunks)
}

pub(super) fn expand_shadow_chunk_for_move(
    shadow_chunks: &mut [TerrainSpatialChunk],
    old: [f32; 3],
    p: [f32; 3],
) {
    if shadow_chunks.is_empty() || !p.iter().all(|v| v.is_finite()) {
        return;
    }
    let lo = p[1] - 1.0;
    let hi = p[1] + 1.0;
    for chunk in shadow_chunks {
        let hit_old = old[0] >= chunk.min_x
            && old[0] <= chunk.max_x
            && old[2] >= chunk.min_z
            && old[2] <= chunk.max_z;
        let hit_new = p[0] >= chunk.min_x
            && p[0] <= chunk.max_x
            && p[2] >= chunk.min_z
            && p[2] <= chunk.max_z;
        if hit_old || hit_new {
            chunk.min_y = chunk.min_y.min(lo);
            chunk.max_y = chunk.max_y.max(hi);
            if hit_old {
                chunk.min_x = chunk.min_x.min(p[0]);
                chunk.max_x = chunk.max_x.max(p[0]);
                chunk.min_z = chunk.min_z.min(p[2]);
                chunk.max_z = chunk.max_z.max(p[2]);
            }
        }
    }
}

impl TerrainMesh {
    pub fn shadow_index_buffer(&self) -> &wgpu::Buffer {
        self.shadow_index_buffer
            .as_ref()
            .unwrap_or(&self.index_buffer)
    }

    pub fn shadow_chunks(&self) -> &[TerrainSpatialChunk] {
        &self.shadow_chunks
    }

    pub fn height_range_in_xz(
        &self,
        min_x: f32,
        max_x: f32,
        min_z: f32,
        max_z: f32,
    ) -> Option<(f32, f32)> {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for chunk in &self.shadow_chunks {
            if chunk.index_count > 0 && chunk.intersects_xz_box(min_x, max_x, min_z, max_z) {
                lo = lo.min(chunk.min_y);
                hi = hi.max(chunk.max_y);
            }
        }
        (lo.is_finite() && hi.is_finite() && lo <= hi).then_some((lo, hi))
    }

    pub fn extend_shadow_bounds_for_lowered(&mut self, lowered: &[TerrainVertex]) {
        self.lowered_shadow_points.clear();
        if self.shadow_chunks.is_empty() || lowered.is_empty() {
            return;
        }
        for v in lowered {
            let [x, y, z] = v.position;
            if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                continue;
            }
            let lo = y - 1.0;
            let mut lowered_any = false;
            for chunk in &mut self.shadow_chunks {
                if x >= chunk.min_x
                    && x <= chunk.max_x
                    && z >= chunk.min_z
                    && z <= chunk.max_z
                    && lo < chunk.min_y
                {
                    chunk.min_y = lo;
                    lowered_any = true;
                }
            }
            if lowered_any {
                self.lowered_shadow_points.push([x, y, z]);
            }
        }
    }

    fn apply_lowered_shadow_points(&mut self) {
        if self.shadow_chunks.is_empty() || self.lowered_shadow_points.is_empty() {
            return;
        }
        for &[x, y, z] in &self.lowered_shadow_points {
            let lo = y - 1.0;
            for chunk in &mut self.shadow_chunks {
                if x >= chunk.min_x && x <= chunk.max_x && z >= chunk.min_z && z <= chunk.max_z {
                    chunk.min_y = chunk.min_y.min(lo);
                }
            }
        }
    }

    pub(crate) fn expand_shadow_chunks_for_vertices(&mut self, vertex_indices: &[u32]) {
        if self.shadow_chunks.is_empty() || vertex_indices.is_empty() {
            return;
        }
        for &vi in vertex_indices {
            let Some(v) = self.vertices.get(vi as usize) else {
                continue;
            };
            let [x, y, z] = v.position;
            if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                continue;
            }
            let lo = y - 1.0;
            let hi = y + 1.0;
            for chunk in &mut self.shadow_chunks {
                if x >= chunk.min_x && x <= chunk.max_x && z >= chunk.min_z && z <= chunk.max_z {
                    chunk.min_y = chunk.min_y.min(lo);
                    chunk.max_y = chunk.max_y.max(hi);
                }
            }
        }
    }

    fn shadow_chunk_size(&self) -> f32 {
        TERRAIN_SHADOW_CHUNK_CELLS * self.cell_size.max(1.0)
    }

    fn shadow_wobble_pad_xz(&self) -> [f32; 2] {
        let Some(media) = self.media else {
            return [0.0, 0.0];
        };
        let [ax, ay, _] = media.wobble.amplitude;
        let scale = self.cell_size.max(1.0) / 512.0;
        [
            f32::from(ax.unsigned_abs()) * scale,
            f32::from(ay.unsigned_abs()) * scale,
        ]
    }

    pub(super) fn init_shadow_chunks(
        &mut self,
        device: &wgpu::Device,
        indices: &[u32],
        padded_capacity: usize,
    ) {
        if let Some(old) = self.shadow_index_buffer.take() {
            old.destroy();
        }
        let (mut chunked, chunks) = partition_terrain_spatial_chunks(
            &self.vertices,
            indices,
            self.shadow_chunk_size(),
            self.shadow_wobble_pad_xz(),
        );
        if chunks.len() <= 1 && padded_capacity <= indices.len() {
            self.shadow_chunks = chunks;
            return;
        }
        let cap = padded_capacity.max(chunked.len());
        if cap > chunked.len() {
            chunked.resize(cap, 0);
        }
        self.shadow_index_buffer = Some(device.create_buffer_init(
            &wgpu::util::BufferInitDescriptor {
                label: Some("Terrain Shadow Index Buffer"),
                contents: bytemuck::cast_slice(&chunked),
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            },
        ));
        self.shadow_chunks = chunks;
    }

    pub(crate) fn rebuild_shadow_chunks(
        &mut self,
        device: Option<&wgpu::Device>,
        queue: &wgpu::Queue,
    ) {
        let Some(slots) = self.slots.as_ref() else {
            return;
        };
        let (chunked, chunks) = partition_terrain_spatial_chunks(
            &self.vertices,
            &slots.indices,
            self.shadow_chunk_size(),
            self.shadow_wobble_pad_xz(),
        );
        let bytes = (chunked.len() * core::mem::size_of::<u32>()) as u64;
        let needs_alloc = self
            .shadow_index_buffer
            .as_ref()
            .is_none_or(|b| bytes > b.size());
        if needs_alloc {
            let Some(dev) = device else {
                if let Some(old) = self.shadow_index_buffer.take() {
                    old.destroy();
                }
                self.shadow_chunks.clear();
                return;
            };
            let next = dev.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Terrain Shadow Index Buffer"),
                size: (ripple::index_capacity(chunked.len()) * core::mem::size_of::<u32>()) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            if let Some(old) = self.shadow_index_buffer.replace(next) {
                old.destroy();
            }
        }
        if !chunked.is_empty()
            && let Some(buf) = self.shadow_index_buffer.as_ref()
        {
            queue.write_buffer(buf, 0, bytemuck::cast_slice(&chunked));
        }
        self.shadow_chunks = chunks;
        self.apply_lowered_shadow_points();
    }
}
