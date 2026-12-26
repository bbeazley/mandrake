use super::build::MEDIA_WRITE_GAP;
use super::occluder::move_occluder_triangles_tracked;
use super::{MediaVertex, OccluderDepth, TerrainMesh};
use crate::media::MediaSurface;
use crate::vertex::{OccluderVertex, TerrainVertex};
use core::ops::Range;
use wgpu::util::DeviceExt;

pub(crate) const MEDIA_SCATTER_SHADER_SRC: &str = include_str!("../../shaders/media_scatter.wgsl");

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MediaMid {
    pub index: u32,
    pub corners: [Result<MediaVertex, [f32; 3]>; 2],
}

#[derive(Clone, Copy, Debug)]
pub(super) struct UniqueMediaGrid {
    phase_base: i32,
    col_512: i32,
    row_512: i32,
    media_height: i32,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum MidCornerRef {
    Grid(u32),
    Fixed([f32; 3]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum MidCornerKey {
    Grid(u32),
    Fixed([u32; 3]),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct UniqueMediaMid {
    a: MidCornerRef,
    b: MidCornerRef,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct MediaScatter {
    pub dst: u32,
    pub src: u32,
}

const GPU_SCATTER_WORKGROUP_SIZE: u32 = 64;
const GPU_SCATTER_MIN_ENTRIES: usize = 256;

pub(super) fn supports_compute_scatter(device: &wgpu::Device) -> bool {
    let limits = device.limits();
    limits.max_compute_workgroups_per_dimension > 0
        && limits.max_storage_buffers_per_shader_stage >= 3
        && limits.max_compute_invocations_per_workgroup >= GPU_SCATTER_WORKGROUP_SIZE
        && limits.max_compute_workgroup_size_x >= GPU_SCATTER_WORKGROUP_SIZE
}

pub(super) struct MediaScatterPipeline {
    pipeline: wgpu::ComputePipeline,
    bind_group_layout: wgpu::BindGroupLayout,
}

impl MediaScatterPipeline {
    fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Terrain Media Scatter Shader"),
            source: wgpu::ShaderSource::Wgsl(MEDIA_SCATTER_SHADER_SRC.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Terrain Media Scatter Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Terrain Media Scatter Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Terrain Media Scatter Pipeline"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("cs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        Self {
            pipeline,
            bind_group_layout,
        }
    }
}

pub(super) struct MediaScatterGpu {
    positions_buffer: wgpu::Buffer,
    _scatters_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    workgroups: u32,
}

impl Drop for MediaScatterGpu {
    fn drop(&mut self) {
        self.positions_buffer.destroy();
        self._scatters_buffer.destroy();
    }
}

pub(super) struct MediaSchedule {
    pub grids: Vec<UniqueMediaGrid>,
    pub mids: Vec<UniqueMediaMid>,
    pub scatters: Vec<MediaScatter>,
    pub occluder_triangles: Vec<u32>,
    pub positions: Vec<[f32; 3]>,
    pub positions_valid: bool,
    pub gpu: Option<MediaScatterGpu>,
}

impl MediaSchedule {
    pub(super) fn build(
        media_vertices: &[MediaVertex],
        media_mids: &[MediaMid],
        media_occluder_triangles: &[u32],
        occluder_depth: &[OccluderDepth],
    ) -> Self {
        let mut grid_map: std::collections::HashMap<(i32, i32, i16), u32> =
            std::collections::HashMap::new();
        let mut grids = Vec::new();
        let mut intern_grid = |v: &MediaVertex| -> u32 {
            let key = (v.col, v.row, v.media_height);
            *grid_map.entry(key).or_insert_with(|| {
                let id = grids.len() as u32;
                grids.push(UniqueMediaGrid {
                    phase_base: v
                        .col
                        .wrapping_mul(0x179)
                        .wrapping_add(v.row.wrapping_mul(0xd3)),
                    col_512: v.col * 512,
                    row_512: v.row * 512,
                    media_height: i32::from(v.media_height),
                });
                id
            })
        };

        let mut direct = Vec::with_capacity(media_vertices.len());
        for v in media_vertices {
            if v.index == u32::MAX {
                continue;
            }
            let g = intern_grid(v);
            direct.push((v.index, g));
        }

        let mut mid_map: std::collections::HashMap<(MidCornerKey, MidCornerKey), u32> =
            std::collections::HashMap::new();
        let mut mids = Vec::new();
        let mut mid_entries = Vec::with_capacity(media_mids.len());
        for m in media_mids {
            if m.index == u32::MAX {
                continue;
            }
            let mut resolve = |c: Result<MediaVertex, [f32; 3]>| match c {
                Ok(v) => {
                    let g = intern_grid(&v);
                    (MidCornerKey::Grid(g), MidCornerRef::Grid(g))
                }
                Err(p) => (
                    MidCornerKey::Fixed([p[0].to_bits(), p[1].to_bits(), p[2].to_bits()]),
                    MidCornerRef::Fixed(p),
                ),
            };
            let (ka, ra) = resolve(m.corners[0]);
            let (kb, rb) = resolve(m.corners[1]);
            let (key, mid) = if ka <= kb {
                ((ka, kb), UniqueMediaMid { a: ra, b: rb })
            } else {
                ((kb, ka), UniqueMediaMid { a: rb, b: ra })
            };
            let mid_id = *mid_map.entry(key).or_insert_with(|| {
                let id = mids.len() as u32;
                mids.push(mid);
                id
            });
            mid_entries.push((m.index, mid_id));
        }

        let n_grids = grids.len() as u32;
        let mut scatters = Vec::with_capacity(direct.len() + mid_entries.len());
        for (dst, g) in direct {
            scatters.push(MediaScatter { dst, src: g });
        }
        for (dst, mid_id) in mid_entries {
            scatters.push(MediaScatter {
                dst,
                src: n_grids + mid_id,
            });
        }
        scatters.sort_unstable_by_key(|s| s.dst);

        let mut occluder_triangles: Vec<u32> = media_occluder_triangles
            .iter()
            .copied()
            .filter(|&t| {
                occluder_depth
                    .get(t as usize)
                    .is_some_and(|d| !d.0.is_empty())
            })
            .collect();
        occluder_triangles.sort_unstable();
        occluder_triangles.dedup();

        let positions = vec![[0.0; 3]; grids.len() + mids.len()];
        Self {
            grids,
            mids,
            scatters,
            occluder_triangles,
            positions,
            positions_valid: false,
            gpu: None,
        }
    }

    fn init_gpu(
        &mut self,
        device: &wgpu::Device,
        vertex_buffer: &wgpu::Buffer,
        pipeline: &MediaScatterPipeline,
    ) {
        if self.scatters.len() < GPU_SCATTER_MIN_ENTRIES || self.positions.is_empty() {
            return;
        }
        let limits = device.limits();
        let max_binding = limits.max_storage_buffer_binding_size;
        let max_buffer = limits.max_buffer_size;
        let pos_bytes = (self.positions.len() * core::mem::size_of::<[f32; 3]>()) as u64;
        let scat_bytes = (self.scatters.len() * core::mem::size_of::<MediaScatter>()) as u64;
        let workgroups = (self.scatters.len() as u32).div_ceil(GPU_SCATTER_WORKGROUP_SIZE);
        if pos_bytes > max_binding
            || scat_bytes > max_binding
            || vertex_buffer.size() > max_binding
            || pos_bytes > max_buffer
            || scat_bytes > max_buffer
            || vertex_buffer.size() > max_buffer
            || workgroups > limits.max_compute_workgroups_per_dimension
        {
            return;
        }
        let positions_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Terrain Media Positions Buffer"),
            size: pos_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let scatters_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Terrain Media Scatters Buffer"),
            contents: bytemuck::cast_slice(&self.scatters),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Terrain Media Scatter Bind Group"),
            layout: &pipeline.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: positions_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: scatters_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: vertex_buffer.as_entire_binding(),
                },
            ],
        });
        self.gpu = Some(MediaScatterGpu {
            positions_buffer,
            _scatters_buffer: scatters_buffer,
            bind_group,
            workgroups,
        });
    }

    pub(super) fn compute_positions(
        &mut self,
        media: Option<MediaSurface>,
        cell_size: f32,
        half_w: f32,
        half_d: f32,
        local_time: i32,
        sine: &[i16; 1024],
    ) -> bool {
        let n_grids = self.grids.len();
        let (grid_pos, mid_pos) = self.positions.split_at_mut(n_grids);
        let wobble = media.map(|m| m.wobble).unwrap_or_default();
        let [ax, ay, az] = wobble.amplitude.map(i32::from);
        let [fx, fy, fz] = wobble.frequency.map(i32::from);
        let first = !self.positions_valid;
        if (ax | ay | az) == 0 {
            if !first {
                return false;
            }
            for (g, out) in self.grids.iter().zip(grid_pos.iter_mut()) {
                let wx = g.col_512 as f32 / 512.0;
                let wy = g.row_512 as f32 / 512.0;
                *out = [
                    half_w - wx * cell_size,
                    g.media_height as f32 / 512.0,
                    wy * cell_size - half_d,
                ];
            }
        } else {
            let mut any_changed = first;
            for (g, out) in self.grids.iter().zip(grid_pos.iter_mut()) {
                let t = local_time.wrapping_add(g.phase_base);
                let dx = if ax != 0 {
                    let idx =
                        ((t.wrapping_mul(fx).wrapping_add(0x20) as u32 & 0xffff) >> 6) as usize;
                    (ax * i32::from(sine[idx])) >> 14
                } else {
                    0
                };
                let dy = if ay != 0 {
                    let idx =
                        ((t.wrapping_mul(fy).wrapping_add(0x20) as u32 & 0xffff) >> 6) as usize;
                    (ay * i32::from(sine[idx])) >> 14
                } else {
                    0
                };
                let dz = if az != 0 {
                    let idx =
                        ((t.wrapping_mul(fz).wrapping_add(0x20) as u32 & 0xffff) >> 6) as usize;
                    (az * i32::from(sine[idx])) >> 14
                } else {
                    0
                };
                let wx = (g.col_512 + dx) as f32 / 512.0;
                let wy = (g.row_512 + dy) as f32 / 512.0;
                let next = [
                    half_w - wx * cell_size,
                    (g.media_height + dz) as f32 / 512.0,
                    wy * cell_size - half_d,
                ];
                if next != *out {
                    *out = next;
                    any_changed = true;
                }
            }
            if !any_changed {
                return false;
            }
        }
        for (m, out) in self.mids.iter().zip(mid_pos.iter_mut()) {
            let a = match m.a {
                MidCornerRef::Grid(g) => grid_pos[g as usize],
                MidCornerRef::Fixed(p) => p,
            };
            let b = match m.b {
                MidCornerRef::Grid(g) => grid_pos[g as usize],
                MidCornerRef::Fixed(p) => p,
            };
            *out = [
                (a[0] + b[0]) * 0.5,
                (a[1] + b[1]) * 0.5,
                (a[2] + b[2]) * 0.5,
            ];
        }
        self.positions_valid = true;
        true
    }
}

pub(super) fn media_vertex_render_position(
    v: &MediaVertex,
    media: Option<MediaSurface>,
    cell_size: f32,
    half_w: f32,
    half_d: f32,
    local_time: i32,
    sine: &[i16; 1024],
) -> [f32; 3] {
    let [dx, dy, dz] = media.map_or([0; 3], |m| m.wobble.offset(v.col, v.row, local_time, sine));
    let wx = (v.col * 512 + dx) as f32 / 512.0;
    let wy = (v.row * 512 + dy) as f32 / 512.0;
    [
        half_w - wx * cell_size,
        (i32::from(v.media_height) + dz) as f32 / 512.0,
        wy * cell_size - half_d,
    ]
}

#[cfg(test)]
pub(super) fn move_media_mids_tracked(
    vertices: &mut [TerrainVertex],
    mids: &[MediaMid],
    position_of: impl Fn(&MediaVertex) -> [f32; 3],
    moved_indices: &mut Vec<u32>,
) -> bool {
    let before = moved_indices.len();
    for mid in mids.iter().filter(|m| m.index != u32::MAX) {
        let [a, b] = mid
            .corners
            .map(|c| c.map_or_else(|p| p, |v| position_of(&v)));
        let p = core::array::from_fn(|i| (a[i] + b[i]) * 0.5);
        let at = &mut vertices[mid.index as usize].position;
        if *at != p {
            *at = p;
            moved_indices.push(mid.index);
        }
    }
    moved_indices.len() != before
}

#[cfg(test)]
pub(super) fn move_media_mids(
    vertices: &mut [TerrainVertex],
    mids: &[MediaMid],
    position_of: impl Fn(&MediaVertex) -> [f32; 3],
) -> bool {
    let mut moved = Vec::new();
    move_media_mids_tracked(vertices, mids, position_of, &mut moved)
}

#[cfg(test)]
pub(super) fn move_media_vertices_tracked(
    vertices: &mut [TerrainVertex],
    media_vertices: &[MediaVertex],
    mut position_of: impl FnMut(&MediaVertex) -> [f32; 3],
    moved_indices: &mut Vec<u32>,
) -> bool {
    let before = moved_indices.len();
    for v in media_vertices.iter().filter(|v| v.index != u32::MAX) {
        let pos = position_of(v);
        if vertices[v.index as usize].position != pos {
            vertices[v.index as usize].position = pos;
            moved_indices.push(v.index);
        }
    }
    moved_indices.len() != before
}

pub(super) fn collect_sorted_runs(items: &[u32], gap: u32, out: &mut Vec<Range<u32>>) {
    out.clear();
    let mut cur: Option<Range<u32>> = None;
    for &i in items {
        match &mut cur {
            Some(run) if i - run.end <= gap => run.end = i + 1,
            Some(run) => {
                out.push(run.clone());
                *run = i..i + 1;
            }
            None => cur = Some(i..i + 1),
        }
    }
    if let Some(run) = cur {
        out.push(run);
    }
}

#[cfg(test)]
pub(super) fn collect_dirty_media_runs(moved: &mut Vec<u32>, gap: u32, out: &mut Vec<Range<u32>>) {
    out.clear();
    if moved.is_empty() {
        return;
    }
    if !moved.is_sorted() {
        moved.sort_unstable();
    }
    moved.dedup();
    for &i in moved.iter() {
        match out.last_mut() {
            Some(run) if i - run.end <= gap => run.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
}

impl TerrainMesh {
    pub(crate) fn invalidate_media_schedule(&mut self) {
        if let Some(mut schedule) = self.media_schedule.take()
            && let Some(gpu) = schedule.gpu.take()
        {
            self.pending_retire_media_scatter.push(gpu);
        }
    }

    pub fn update_media(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        local_time: i32,
        sine: &[i16; 1024],
    ) {
        const {
            assert!(core::mem::size_of::<TerrainVertex>() == 24);
            assert!(core::mem::offset_of!(TerrainVertex, position) == 0);
            assert!(
                core::mem::size_of::<TerrainVertex>()
                    .is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT as usize)
            );
            assert!(
                core::mem::size_of::<OccluderVertex>()
                    .is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT as usize)
            );
        }
        if self.media_time == Some(local_time) {
            return;
        }
        self.media_time = Some(local_time);
        // Retire GPU scatter buffers that were invalidated on an earlier tick
        // (guaranteed post-submit, avoiding Firefox WebGPU invalid-buffer errors).
        self.retired_media_scatter.clear();
        std::mem::swap(
            &mut self.retired_media_scatter,
            &mut self.pending_retire_media_scatter,
        );
        if self.media_vertices.is_empty() && self.media_mids.is_empty() {
            return;
        }
        let mut schedule = self.media_schedule.take().unwrap_or_else(|| {
            let mut s = MediaSchedule::build(
                &self.media_vertices,
                &self.media_mids,
                &self.media_occluder_triangles,
                &self.occluder_depth,
            );
            if self.vertex_buffer_is_storage && s.scatters.len() >= GPU_SCATTER_MIN_ENTRIES {
                let pipeline = self
                    .media_scatter_pipeline
                    .get_or_insert_with(|| MediaScatterPipeline::new(device));
                s.init_gpu(device, &self.vertex_buffer, pipeline);
            }
            s
        });
        if schedule.scatters.is_empty() {
            self.media_schedule = Some(schedule);
            return;
        }

        let was_valid = schedule.positions_valid;
        if !schedule.compute_positions(
            self.media,
            self.cell_size,
            self.half_w,
            self.half_d,
            local_time,
            sine,
        ) {
            self.media_schedule = Some(schedule);
            return;
        }

        if let (Some(gpu), Some(pipeline)) = (&schedule.gpu, &self.media_scatter_pipeline) {
            let positions = schedule.positions.as_slice();
            let vertices = self.vertices.as_mut_slice();
            let static_media = self.media.is_none_or(|m| m.wobble.amplitude == [0, 0, 0]);
            let mut any_vertex_changed = !static_media || was_valid;
            if static_media && !was_valid {
                for &s in &schedule.scatters {
                    let pos = positions[s.src as usize];
                    let dst = &mut vertices[s.dst as usize].position;
                    if *dst != pos {
                        *dst = pos;
                        any_vertex_changed = true;
                    }
                }
            } else {
                for &s in &schedule.scatters {
                    vertices[s.dst as usize].position = positions[s.src as usize];
                }
            }

            if !any_vertex_changed {
                self.media_schedule = Some(schedule);
                return;
            }

            queue.write_buffer(&gpu.positions_buffer, 0, bytemuck::cast_slice(positions));
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Terrain Media Scatter Pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&pipeline.pipeline);
                pass.set_bind_group(0, &gpu.bind_group, &[]);
                pass.dispatch_workgroups(gpu.workgroups, 1, 1);
            }

            self.media_dirty_vertex_runs.clear();
            self.update_media_occluders(&schedule.occluder_triangles);
            self.media_schedule = Some(schedule);
            self.upload_dirty_media_runs(device, queue, encoder);
            return;
        }

        self.media_dirty_vertex_runs.clear();
        let mut cur_run: Option<Range<u32>> = None;
        for &s in &schedule.scatters {
            let pos = schedule.positions[s.src as usize];
            let dst_pos = &mut self.vertices[s.dst as usize].position;
            if *dst_pos != pos {
                *dst_pos = pos;
                match &mut cur_run {
                    Some(run) if s.dst - run.end <= MEDIA_WRITE_GAP => run.end = s.dst + 1,
                    Some(run) => {
                        self.media_dirty_vertex_runs.push(run.clone());
                        *run = s.dst..s.dst + 1;
                    }
                    None => cur_run = Some(s.dst..s.dst + 1),
                }
            }
        }
        if let Some(run) = cur_run {
            self.media_dirty_vertex_runs.push(run);
        }

        if self.media_dirty_vertex_runs.is_empty() {
            self.media_schedule = Some(schedule);
            return;
        }

        self.update_media_occluders(&schedule.occluder_triangles);
        self.media_schedule = Some(schedule);
        self.upload_dirty_media_runs(device, queue, encoder);
    }

    fn update_media_occluders(&mut self, occluder_triangles: &[u32]) {
        self.media_dirty_occluder_runs.clear();
        if occluder_triangles.is_empty() {
            return;
        }
        self.media_moved_occluders.clear();
        move_occluder_triangles_tracked(
            &self.vertices,
            &self.occluder_indices,
            &self.occluder_depth,
            occluder_triangles,
            &mut self.occluders,
            &mut self.media_moved_occluders,
        );
        collect_sorted_runs(
            &self.media_moved_occluders,
            MEDIA_WRITE_GAP / 3,
            &mut self.media_dirty_occluder_runs,
        );
    }

    fn upload_dirty_media_runs(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        let vert_stride = core::mem::size_of::<TerrainVertex>() as u64;
        let occ_tri_stride = 3 * core::mem::size_of::<OccluderVertex>() as u64;
        let total_runs = self.media_dirty_vertex_runs.len() + self.media_dirty_occluder_runs.len();
        if total_runs == 0 {
            return;
        }

        let mut needed = 0u64;
        for run in &self.media_dirty_vertex_runs {
            needed += u64::from(run.end - run.start) * vert_stride;
        }
        for run in &self.media_dirty_occluder_runs {
            needed += u64::from(run.end - run.start) * occ_tri_stride;
        }
        let Some(needed_nz) = core::num::NonZeroU64::new(needed) else {
            return;
        };

        if total_runs == 1 {
            if let Some(run) = self.media_dirty_vertex_runs.first() {
                queue.write_buffer(
                    &self.vertex_buffer,
                    u64::from(run.start) * vert_stride,
                    bytemuck::cast_slice(&self.vertices[run.start as usize..run.end as usize]),
                );
            } else if let Some(run) = self.media_dirty_occluder_runs.first() {
                queue.write_buffer(
                    &self.occluder_buffer,
                    u64::from(run.start) * occ_tri_stride,
                    bytemuck::cast_slice(
                        &self.occluders[run.start as usize * 3..run.end as usize * 3],
                    ),
                );
            }
            return;
        }

        if self
            .media_staging
            .as_ref()
            .is_none_or(|buf| buf.size() < needed)
        {
            let next = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Terrain Media Staging Buffer"),
                size: needed,
                usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            if let Some(old) = self.media_staging.replace(next) {
                old.destroy();
            }
        }
        let staging = self.media_staging.as_ref().unwrap();
        if let Some(mut view) = queue.write_buffer_with(staging, 0, needed_nz) {
            let mut off = 0usize;
            for run in &self.media_dirty_vertex_runs {
                let bytes: &[u8] =
                    bytemuck::cast_slice(&self.vertices[run.start as usize..run.end as usize]);
                view.slice(off..off + bytes.len()).copy_from_slice(bytes);
                off += bytes.len();
            }
            for run in &self.media_dirty_occluder_runs {
                let bytes: &[u8] = bytemuck::cast_slice(
                    &self.occluders[run.start as usize * 3..run.end as usize * 3],
                );
                view.slice(off..off + bytes.len()).copy_from_slice(bytes);
                off += bytes.len();
            }
            debug_assert_eq!(off as u64, needed);
        }

        let mut src_off = 0u64;
        for run in &self.media_dirty_vertex_runs {
            let len = u64::from(run.end - run.start) * vert_stride;
            if len == 0 {
                continue;
            }
            let dst_off = u64::from(run.start) * vert_stride;
            encoder.copy_buffer_to_buffer(staging, src_off, &self.vertex_buffer, dst_off, len);
            src_off += len;
        }
        for run in &self.media_dirty_occluder_runs {
            let len = u64::from(run.end - run.start) * occ_tri_stride;
            if len == 0 {
                continue;
            }
            let dst_off = u64::from(run.start) * occ_tri_stride;
            encoder.copy_buffer_to_buffer(staging, src_off, &self.occluder_buffer, dst_off, len);
            src_off += len;
        }
        debug_assert_eq!(src_off, needed);
    }
}
