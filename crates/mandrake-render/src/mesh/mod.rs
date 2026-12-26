mod build;
mod media_scatter;
mod occluder;
mod spatial;
#[cfg(test)]
mod tests;
mod topology;

#[path = "../mesh_ripple.rs"]
pub mod ripple;
pub use ripple::{
    LodCell, RippleUpload, VertexSource, make_cell_region_high_lod, recalculate_lod_for_cell_region,
};

pub use build::{grid_vertices, landscape_geometry, media_vertices};
#[cfg(test)]
pub(crate) use media_scatter::MEDIA_SCATTER_SHADER_SRC;
pub use occluder::{DepthPoint, OccluderDepth};
pub use spatial::{
    TERRAIN_SHADOW_CHUNK_CELLS, TerrainSpatialChunk, partition_terrain_spatial_chunks,
};
pub use topology::{
    AveragedVertex, DetailHalf, LodTriangle, block_triangles, detail_block_averaged,
    detail_block_halves, detail_block_word, detail_block_word_filtered, detail_depth_group,
    is_media_triangle, landscape_triangles, lod_block_triangles,
};

use crate::media::MediaSurface;
use crate::vertex::{OccluderVertex, TerrainVertex};
use build::{MEDIA_WRITE_GAP, cell_render_height, write_runs};
use core::ops::Range;
use media_scatter::{
    MediaMid, MediaScatterGpu, MediaScatterPipeline, MediaSchedule, media_vertex_render_position,
    supports_compute_scatter,
};
use occluder::{EMPTY_OCCLUDER, move_occluder_triangles};
use spatial::expand_shadow_chunk_for_move;
use topology::{LOD_FAN_SIDES, block_diagonal, wound_block_triangles};
use wgpu::util::DeviceExt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OccluderRule {
    #[default]
    Myth2,
    TflBuckets,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaVertex {
    pub index: u32,
    pub col: i32,
    pub row: i32,
    pub media_height: i16,
}

pub struct TerrainMesh {
    pub occluder_rule: OccluderRule,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub num_indices: u32,
    shadow_index_buffer: Option<wgpu::Buffer>,
    shadow_chunks: Vec<TerrainSpatialChunk>,
    lowered_shadow_points: Vec<[f32; 3]>,
    pub num_media_indices: u32,
    pub occluder_buffer: wgpu::Buffer,
    pub num_occluder_vertices: u32,
    vertices: Vec<TerrainVertex>,
    occluders: Vec<OccluderVertex>,
    occluder_indices: Vec<u32>,
    occluder_depth: Vec<OccluderDepth>,
    media: Option<MediaSurface>,
    media_vertices: Vec<MediaVertex>,
    media_occluder_triangles: Vec<u32>,
    media_vertex_runs: Vec<Range<u32>>,
    media_occluder_runs: Vec<Range<u32>>,
    media_moved_occluders: Vec<u32>,
    media_dirty_vertex_runs: Vec<Range<u32>>,
    media_dirty_occluder_runs: Vec<Range<u32>>,
    media_staging: Option<wgpu::Buffer>,
    media_schedule: Option<MediaSchedule>,
    pending_retire_media_scatter: Vec<MediaScatterGpu>,
    retired_media_scatter: Vec<MediaScatterGpu>,
    media_scatter_pipeline: Option<MediaScatterPipeline>,
    vertex_buffer_is_storage: bool,
    cell_size: f32,
    half_w: f32,
    half_d: f32,
    pub detail_buffer: Option<wgpu::Buffer>,
    media_mids: Vec<MediaMid>,
    ripple_cells: Option<ripple::RippleCells>,
    slots: Option<ripple::BlockSlots>,
    detail_vertices: Vec<crate::detail::DetailVertex>,
    vertex_sources: Option<Vec<VertexSource>>,
    cpu_drawn_indices: Option<Vec<u32>>,
    grid_positions: Option<Vec<[f32; 3]>>,
    grid_dependents: Option<Vec<Vec<u32>>>,
    moved_entries_scratch: Vec<u32>,
    media_time: Option<i32>,
}

impl Drop for TerrainMesh {
    fn drop(&mut self) {
        self.vertex_buffer.destroy();
        self.index_buffer.destroy();
        if let Some(buf) = &self.shadow_index_buffer {
            buf.destroy();
        }
        self.occluder_buffer.destroy();
        if let Some(buf) = &self.media_staging {
            buf.destroy();
        }
        if let Some(buf) = &self.detail_buffer {
            buf.destroy();
        }
    }
}

impl TerrainMesh {
    pub fn from_raw(
        device: &wgpu::Device,
        label: &str,
        vertices: &[TerrainVertex],
        indices: &[u32],
    ) -> Self {
        Self::from_raw_with_occluders(device, label, vertices, indices, indices)
    }

    pub fn from_raw_with_occluders(
        device: &wgpu::Device,
        label: &str,
        vertices: &[TerrainVertex],
        indices: &[u32],
        occluder_indices: &[u32],
    ) -> Self {
        let depth = occluder_indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| OccluderDepth::corners(*t))
            .collect();
        let mut terrain = Self::from_raw_with_occluder_depth(
            device,
            label,
            vertices,
            indices,
            occluder_indices,
            depth,
        );
        terrain.init_shadow_chunks(device, indices, indices.len());
        terrain
    }

    pub(super) fn from_raw_with_occluder_depth(
        device: &wgpu::Device,
        label: &str,
        vertices: &[TerrainVertex],
        indices: &[u32],
        occluder_indices: &[u32],
        occluder_depth: Vec<OccluderDepth>,
    ) -> Self {
        let vertex_bytes = std::mem::size_of_val(vertices) as u64;
        let vertex_buffer_is_storage = supports_compute_scatter(device)
            && vertex_bytes <= device.limits().max_storage_buffer_binding_size;
        let mut vertex_usage = wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST;
        if vertex_buffer_is_storage {
            vertex_usage |= wgpu::BufferUsages::STORAGE;
        }
        #[cfg(test)]
        {
            vertex_usage |= wgpu::BufferUsages::COPY_SRC;
        }
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{} Vertex Buffer", label)),
            contents: bytemuck::cast_slice(vertices),
            usage: vertex_usage,
        });

        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{} Index Buffer", label)),
            contents: bytemuck::cast_slice(indices),
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        });

        let mut occluders =
            vec![<OccluderVertex as bytemuck::Zeroable>::zeroed(); occluder_indices.len() / 3 * 3];
        let all: Vec<u32> = (0..occluder_depth.len() as u32).collect();
        move_occluder_triangles(
            vertices,
            occluder_indices,
            &occluder_depth,
            &all,
            &mut occluders,
        );
        let occluder_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{} Occluder Buffer", label)),
            contents: bytemuck::cast_slice(if occluders.is_empty() {
                &EMPTY_OCCLUDER
            } else {
                &occluders[..]
            }),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });

        Self {
            occluder_rule: OccluderRule::Myth2,
            vertex_buffer,
            index_buffer,
            num_indices: indices.len() as u32,
            shadow_index_buffer: None,
            shadow_chunks: Vec::new(),
            lowered_shadow_points: Vec::new(),
            num_media_indices: 0,
            occluder_buffer,
            num_occluder_vertices: occluders.len() as u32,
            vertices: vertices.to_vec(),
            occluders,
            occluder_indices: occluder_indices.to_vec(),
            occluder_depth,
            media: None,
            media_vertices: Vec::new(),
            media_occluder_triangles: Vec::new(),
            media_vertex_runs: Vec::new(),
            media_occluder_runs: Vec::new(),
            media_moved_occluders: Vec::new(),
            media_dirty_vertex_runs: Vec::new(),
            media_dirty_occluder_runs: Vec::new(),
            media_staging: None,
            media_schedule: None,
            pending_retire_media_scatter: Vec::new(),
            retired_media_scatter: Vec::new(),
            media_scatter_pipeline: None,
            vertex_buffer_is_storage,
            cell_size: 1.0,
            half_w: 0.0,
            half_d: 0.0,
            detail_buffer: None,
            media_mids: Vec::new(),
            ripple_cells: None,
            slots: None,
            detail_vertices: Vec::new(),
            vertex_sources: None,
            cpu_drawn_indices: None,
            grid_positions: None,
            grid_dependents: None,
            moved_entries_scratch: Vec::new(),
            media_time: None,
        }
    }

    pub(super) fn init_detail_grid_tracking(
        &mut self,
        mesh: &mandrake_tag::MeshTag,
        cell_size: f32,
        mesh_flags: u32,
        live_entries: usize,
    ) {
        let Some(sources) = self.vertex_sources.as_ref() else {
            return;
        };
        let grid = grid_vertices(mesh, cell_size, mesh_flags);
        let positions: Vec<[f32; 3]> = grid.iter().map(|v| v.position).collect();
        let mut dependents: Vec<Vec<u32>> = vec![Vec::new(); positions.len()];
        for (e, &source) in sources.iter().take(live_entries).enumerate() {
            let e = e as u32;
            match source {
                VertexSource::Grid(g) => {
                    if let Some(list) = dependents.get_mut(g as usize) {
                        list.push(e);
                    }
                }
                VertexSource::Mean(a, b) => {
                    if let Some(list) = dependents.get_mut(a as usize) {
                        list.push(e);
                    }
                    if b != a
                        && let Some(list) = dependents.get_mut(b as usize)
                    {
                        list.push(e);
                    }
                }
            }
        }
        self.grid_positions = Some(positions);
        self.grid_dependents = Some(dependents);
    }

    fn move_detail_vertices_inner(
        &mut self,
        queue: &wgpu::Queue,
        moved: &[(u32, [f32; 3])],
        expand_shadows: bool,
    ) {
        self.moved_entries_scratch.clear();
        let (Some(sources), Some(grid_pos), Some(dependents)) = (
            self.vertex_sources.as_ref(),
            self.grid_positions.as_mut(),
            self.grid_dependents.as_ref(),
        ) else {
            return;
        };
        for &(g, p) in moved {
            let Some(slot) = grid_pos.get_mut(g as usize) else {
                continue;
            };
            *slot = p;
            if let Some(deps) = dependents.get(g as usize) {
                self.moved_entries_scratch.extend_from_slice(deps);
            }
        }
        if self.moved_entries_scratch.is_empty() {
            return;
        }
        self.moved_entries_scratch.sort_unstable();
        self.moved_entries_scratch.dedup();

        let mut run: Option<(u32, u32)> = None;
        let write =
            |vertex_buffer: &wgpu::Buffer, vertices: &[TerrainVertex], (a, b): (u32, u32)| {
                queue.write_buffer(
                    vertex_buffer,
                    u64::from(a) * std::mem::size_of::<TerrainVertex>() as u64,
                    bytemuck::cast_slice(&vertices[a as usize..b as usize]),
                );
            };
        for &e in &self.moved_entries_scratch {
            let new_pos = match sources.get(e as usize).copied() {
                Some(VertexSource::Grid(g)) => {
                    let Some(&pos) = grid_pos.get(g as usize) else {
                        continue;
                    };
                    pos
                }
                Some(VertexSource::Mean(a, b)) => {
                    let (Some(&pa), Some(&pb)) =
                        (grid_pos.get(a as usize), grid_pos.get(b as usize))
                    else {
                        continue;
                    };
                    [
                        (pa[0] + pb[0]) * 0.5,
                        (pa[1] + pb[1]) * 0.5,
                        (pa[2] + pb[2]) * 0.5,
                    ]
                }
                None => continue,
            };
            let Some(v) = self.vertices.get_mut(e as usize) else {
                continue;
            };
            if expand_shadows {
                let old = v.position;
                v.position = new_pos;
                expand_shadow_chunk_for_move(&mut self.shadow_chunks, old, new_pos);
            } else {
                v.position = new_pos;
            }
            run = match run {
                Some((a, b)) if e - b <= MEDIA_WRITE_GAP => Some((a, e + 1)),
                Some(r) => {
                    write(&self.vertex_buffer, &self.vertices, r);
                    Some((e, e + 1))
                }
                None => Some((e, e + 1)),
            };
        }
        if let Some(r) = run {
            write(&self.vertex_buffer, &self.vertices, r);
        }
    }

    pub fn move_vertices(&mut self, queue: &wgpu::Queue, moved: &[(u32, [f32; 3])]) {
        if self.vertex_sources.is_some() {
            self.move_detail_vertices_inner(queue, moved, false);
            return;
        }
        let mut run: Option<(u32, u32)> = None;
        let write = |vertices: &[TerrainVertex], (a, b): (u32, u32)| {
            queue.write_buffer(
                &self.vertex_buffer,
                u64::from(a) * std::mem::size_of::<TerrainVertex>() as u64,
                bytemuck::cast_slice(&vertices[a as usize..b as usize]),
            );
        };
        for &(i, p) in moved {
            let Some(v) = self.vertices.get_mut(i as usize) else {
                continue;
            };
            v.position = p;
            run = match run {
                Some((a, b)) if b == i => Some((a, i + 1)),
                Some(r) => {
                    write(&self.vertices, r);
                    Some((i, i + 1))
                }
                None => Some((i, i + 1)),
            };
        }
        if let Some(r) = run {
            write(&self.vertices, r);
        }
    }

    pub fn move_ground_vertices(&mut self, queue: &wgpu::Queue, moved: &[(u32, [f32; 3])]) {
        if moved.is_empty() {
            return;
        }
        if self.vertex_sources.is_some() {
            self.move_detail_vertices_inner(queue, moved, true);
        } else {
            if !self.shadow_chunks.is_empty() {
                for &(i, p) in moved {
                    let Some(old) = self.vertices.get(i as usize).map(|v| v.position) else {
                        continue;
                    };
                    expand_shadow_chunk_for_move(&mut self.shadow_chunks, old, p);
                }
            }
            self.move_vertices(queue, moved);
            self.moved_entries_scratch.clear();
            self.moved_entries_scratch
                .extend(moved.iter().map(|&(i, _)| i));
            self.moved_entries_scratch.sort_unstable();
            self.moved_entries_scratch.dedup();
        }
        if self.moved_entries_scratch.is_empty() {
            return;
        }
        let live_occ = (self.num_occluder_vertices / 3) as usize;
        let changed = &self.moved_entries_scratch;
        let triangles: Vec<u32> = self
            .occluder_indices
            .as_chunks::<3>()
            .0
            .iter()
            .take(live_occ)
            .enumerate()
            .filter(|&(k, t)| {
                self.occluder_depth
                    .get(k)
                    .is_none_or(|d| !d.0.is_empty())
                    && (t.iter().any(|i| changed.binary_search(i).is_ok())
                        || self.occluder_depth.get(k).is_some_and(|d| {
                            d.0.iter().any(
                                |p| matches!(p, DepthPoint::Vertex(i) if changed.binary_search(i).is_ok()),
                            )
                        }))
            })
            .map(|(k, _)| k as u32)
            .collect();
        move_occluder_triangles(
            &self.vertices,
            &self.occluder_indices,
            &self.occluder_depth,
            &triangles,
            &mut self.occluders,
        );
        let mut k = 0;
        while k < triangles.len() {
            let start = triangles[k];
            let mut end = start + 1;
            k += 1;
            while k < triangles.len() && triangles[k] == end {
                end += 1;
                k += 1;
            }
            queue.write_buffer(
                &self.occluder_buffer,
                u64::from(start) * 3 * std::mem::size_of::<OccluderVertex>() as u64,
                bytemuck::cast_slice(&self.occluders[start as usize * 3..end as usize * 3]),
            );
        }
    }

    pub fn media_vertices(&self) -> &[MediaVertex] {
        &self.media_vertices
    }

    pub fn media_run_counts(&self) -> (usize, usize) {
        (self.media_vertex_runs.len(), self.media_occluder_runs.len())
    }

    pub fn is_plain_grid(&self) -> bool {
        self.vertex_sources.is_none() && self.detail_buffer.is_none()
    }

    pub(crate) fn drawn_indices(&self) -> Option<&[u32]> {
        self.slots
            .as_ref()
            .map(|s| &s.indices[..(self.num_indices as usize).min(s.indices.len())])
            .or_else(|| {
                self.cpu_drawn_indices
                    .as_ref()
                    .map(|idx| &idx[..(self.num_indices as usize).min(idx.len())])
            })
    }

    pub fn lowered_vertices(&self, mesh: &mandrake_tag::MeshTag) -> Vec<TerrainVertex> {
        let vw = usize::from(mesh.cell_width) + 1;
        let vh = usize::from(mesh.cell_height) + 1;
        let grid = |g: u32| -> Option<[f32; 3]> {
            let g = g as usize;
            if g >= vw * vh {
                return None;
            }
            let (c, r) = (g % vw, g / vw);
            let cell = mesh
                .cell_at(c.min(vw - 2), r.min(vh - 2))
                .copied()
                .unwrap_or_default();
            Some([
                self.half_w - c as f32 * self.cell_size,
                f32::from(cell.physical_height) / 512.0,
                r as f32 * self.cell_size - self.half_d,
            ])
        };
        self.vertices
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let source = match &self.vertex_sources {
                    Some(sources) => sources.get(i).copied(),
                    None => Some(VertexSource::Grid(i as u32)),
                };
                let position = match source {
                    Some(VertexSource::Grid(g)) => grid(g),
                    Some(VertexSource::Mean(a, b)) => grid(a)
                        .zip(grid(b))
                        .map(|(a, b)| [0, 1, 2].map(|k| (a[k] + b[k]) * 0.5)),
                    None => None,
                };
                TerrainVertex {
                    position: position.unwrap_or(v.position),
                    ..*v
                }
            })
            .collect()
    }

    pub fn media_vertex_position(
        &self,
        v: &MediaVertex,
        local_time: i32,
        sine: &[i16; 1024],
    ) -> [f32; 3] {
        media_vertex_render_position(
            v,
            self.media,
            self.cell_size,
            self.half_w,
            self.half_d,
            local_time,
            sine,
        )
    }
}
