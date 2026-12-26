use super::media_scatter::MediaMid;
use super::topology::landscape_triangles;
use super::{DepthPoint, MediaVertex, OccluderDepth, TerrainMesh, VertexSource, ripple};
use crate::media::MediaSurface;
use crate::vertex::TerrainVertex;
use core::ops::Range;
use mandrake_tag::mesh::MeshLod;
use wgpu::util::DeviceExt;

pub(super) const MEDIA_WRITE_GAP: u32 = 6;

pub(super) fn cell_render_height(cell: &mandrake_tag::mesh::Myth2Cell, mesh_flags: u32) -> f32 {
    f32::from(crate::media::mesh_vertex_height(
        cell.physical_height,
        cell.media_height,
        cell.flags,
        cell.model_index,
        mesh_flags,
    )) / 512.0
}

pub(super) fn write_runs(items: &[u32], gap: u32) -> Vec<Range<u32>> {
    let mut runs: Vec<Range<u32>> = Vec::new();
    for &i in items {
        match runs.last_mut() {
            Some(run) if i - run.end <= gap => run.end = i + 1,
            _ => runs.push(i..i + 1),
        }
    }
    runs
}

pub(super) fn cols_half(mesh: &mandrake_tag::MeshTag, cell_size: f32) -> (f32, f32) {
    (
        f32::from(mesh.cell_width) * cell_size * 0.5,
        f32::from(mesh.cell_height) * cell_size * 0.5,
    )
}

pub fn landscape_geometry(
    mesh: &mandrake_tag::MeshTag,
    cell_size: f32,
    mesh_flags: u32,
    lod: Option<&MeshLod>,
) -> (Vec<TerrainVertex>, Vec<u32>, u32, Vec<u32>) {
    let vertices = grid_vertices(mesh, cell_size, mesh_flags);
    let tris = landscape_triangles(mesh, lod);
    let mut indices = Vec::with_capacity(tris.len() * 3);
    let mut occluder_indices = Vec::new();
    for (tri, media) in &tris {
        if *media {
            indices.extend_from_slice(tri);
        }
    }
    let num_media_indices = indices.len() as u32;
    for (tri, media) in &tris {
        if !*media {
            indices.extend_from_slice(tri);
            occluder_indices.extend_from_slice(tri);
        }
    }
    (vertices, indices, num_media_indices, occluder_indices)
}

pub fn grid_vertices(
    mesh: &mandrake_tag::MeshTag,
    cell_size: f32,
    mesh_flags: u32,
) -> Vec<TerrainVertex> {
    let cols = mesh.cell_width as u32;
    let rows = mesh.cell_height as u32;
    let vw = cols + 1;
    let vh = rows + 1;
    let (half_w, half_d) = cols_half(mesh, cell_size);
    let height = |c: &mandrake_tag::mesh::Myth2Cell| cell_render_height(c, mesh_flags);

    let mut vertices = Vec::with_capacity((vw * vh) as usize);
    for r in 0..vh {
        for c in 0..vw {
            let x = half_w - (c as f32 * cell_size);
            let z = (r as f32 * cell_size) - half_d;

            let cx = (c as usize).min(mesh.cell_width as usize - 1);
            let cy = (r as usize).min(mesh.cell_height as usize - 1);
            let cell = mesh.cell_at(cx, cy).copied().unwrap_or_default();
            let y = height(&cell);

            let u = c as f32 / cols as f32;
            let v = r as f32 / rows as f32;

            vertices.push(TerrainVertex {
                position: [x, y, z],
                uv: [u, v],
                cell_flags: cell.flags as u32,
            });
        }
    }
    vertices
}

pub fn media_vertices(mesh: &mandrake_tag::MeshTag, mesh_flags: u32) -> Vec<MediaVertex> {
    let vw = u32::from(mesh.cell_width) + 1;
    let mut out = Vec::new();
    for row in 0..mesh.cell_height as usize {
        for col in 0..mesh.cell_width as usize {
            let Some(cell) = mesh.cell_at(col, row) else {
                continue;
            };
            if crate::media::is_media_vertex(cell.flags, cell.model_index, mesh_flags) {
                out.push(MediaVertex {
                    index: row as u32 * vw + col as u32,
                    col: col as i32,
                    row: row as i32,
                    media_height: cell.media_height,
                });
            }
        }
    }
    out
}

struct MediaWritePlan {
    vertices: Vec<MediaVertex>,
    occluder_triangles: Vec<u32>,
    vertex_runs: Vec<Range<u32>>,
    occluder_runs: Vec<Range<u32>>,
}

fn media_write_runs(
    mesh: &mandrake_tag::MeshTag,
    mesh_flags: u32,
    num_vertices: usize,
    indices: &[u32],
    occluder_indices: &[u32],
    gap: u32,
) -> MediaWritePlan {
    let mut used = vec![false; num_vertices];
    for &i in indices {
        used[i as usize] = true;
    }
    let vertices: Vec<MediaVertex> = media_vertices(mesh, mesh_flags)
        .into_iter()
        .filter(|v| used[v.index as usize])
        .collect();
    let mut is_media = vec![false; num_vertices];
    for v in &vertices {
        is_media[v.index as usize] = true;
    }
    let occluder_triangles: Vec<u32> = occluder_indices
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .filter(|(_, tri)| tri.iter().any(|&i| is_media[i as usize]))
        .map(|(t, _)| t as u32)
        .collect();
    let mut vert_indices: Vec<u32> = vertices.iter().map(|v| v.index).collect();
    vert_indices.sort_unstable();
    let vertex_runs = write_runs(&vert_indices, gap);
    let occluder_runs = write_runs(&occluder_triangles, gap / 3);
    MediaWritePlan {
        vertices,
        occluder_triangles,
        vertex_runs,
        occluder_runs,
    }
}

pub(super) fn detail_occluder_depth(
    mesh: &mandrake_tag::MeshTag,
    geometry: &crate::detail::DetailGeometry,
) -> Vec<OccluderDepth> {
    let vw = u32::from(mesh.cell_width) + 1;
    let mut at_grid: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
    for (i, c) in geometry.corners.iter().enumerate() {
        at_grid.entry(c.row * vw + c.col).or_insert(i as u32);
    }
    geometry.depth[geometry.num_media_triangles as usize..]
        .iter()
        .map(|points| {
            OccluderDepth(
                points
                    .iter()
                    .map(|p| match at_grid.get(&p.grid) {
                        Some(&i) if geometry.vertices[i as usize].position == p.position => {
                            DepthPoint::Vertex(i)
                        }
                        _ => DepthPoint::Fixed(p.position),
                    })
                    .collect(),
            )
        })
        .collect()
}

fn detail_media_plan(
    mesh: &mandrake_tag::MeshTag,
    mesh_flags: u32,
    geometry: &crate::detail::DetailGeometry,
    terrain: &TerrainMesh,
) -> (MediaWritePlan, Vec<MediaMid>) {
    let vw = u32::from(mesh.cell_width) + 1;
    let by_grid: std::collections::HashMap<u32, MediaVertex> = media_vertices(mesh, mesh_flags)
        .into_iter()
        .map(|v| (v.index, v))
        .collect();
    let media_at = |(c, r): (u32, u32)| by_grid.get(&(r * vw + c)).copied();
    let mut vertices = Vec::new();
    let mut mids = Vec::new();
    for (i, corner) in geometry.corners.iter().enumerate() {
        let index = i as u32;
        match corner.averaged {
            None => {
                if let Some(v) = media_at((corner.col, corner.row)) {
                    vertices.push(MediaVertex { index, ..v });
                }
            }
            Some(pair) => {
                let corners = pair.map(|(c, r)| {
                    media_at((c, r)).ok_or_else(|| {
                        let g = (r * vw + c) as usize;
                        grid_position(terrain, mesh, g)
                    })
                });
                if corners.iter().any(|c| c.is_ok()) {
                    mids.push(MediaMid { index, corners });
                }
            }
        }
    }
    let n = geometry.vertices.len();
    let mut is_media = vec![false; n];
    for i in vertices
        .iter()
        .map(|v| v.index)
        .chain(mids.iter().map(|m| m.index))
    {
        is_media[i as usize] = true;
    }
    let occluder_triangles: Vec<u32> = terrain
        .occluder_indices
        .as_chunks::<3>()
        .0
        .iter()
        .zip(&terrain.occluder_depth)
        .enumerate()
        .filter(|(_, (tri, depth))| {
            !depth.0.is_empty()
                && (tri.iter().any(|&i| is_media[i as usize])
                    || depth
                        .0
                        .iter()
                        .any(|p| matches!(*p, DepthPoint::Vertex(i) if is_media[i as usize])))
        })
        .map(|(t, _)| t as u32)
        .collect();
    let mut moved: Vec<u32> = (0..n as u32).filter(|&i| is_media[i as usize]).collect();
    moved.sort_unstable();
    let plan = MediaWritePlan {
        vertices,
        vertex_runs: write_runs(&moved, MEDIA_WRITE_GAP),
        occluder_runs: write_runs(&occluder_triangles, MEDIA_WRITE_GAP / 3),
        occluder_triangles,
    };
    (plan, mids)
}

fn grid_position(terrain: &TerrainMesh, mesh: &mandrake_tag::MeshTag, g: usize) -> [f32; 3] {
    let vw = usize::from(mesh.cell_width) + 1;
    let (c, r) = ((g % vw) as u32, (g / vw) as u32);
    let cx = (c as usize).min(mesh.cell_width as usize - 1);
    let cy = (r as usize).min(mesh.cell_height as usize - 1);
    let cell = mesh.cell_at(cx, cy).copied().unwrap_or_default();
    let mesh_flags = terrain.media.map_or(0, |m| m.mesh_flags);
    [
        terrain.half_w - c as f32 * terrain.cell_size,
        cell_render_height(&cell, mesh_flags),
        r as f32 * terrain.cell_size - terrain.half_d,
    ]
}

impl TerrainMesh {
    pub fn generate_grid<F>(
        cols: u32,
        rows: u32,
        cell_size: f32,
        height_fn: F,
    ) -> (Vec<TerrainVertex>, Vec<u32>)
    where
        F: Fn(u32, u32) -> f32,
    {
        let num_verts = ((cols + 1) * (rows + 1)) as usize;
        let mut vertices = Vec::with_capacity(num_verts);

        let half_w = (cols as f32 * cell_size) * 0.5;
        let half_d = (rows as f32 * cell_size) * 0.5;

        for r in 0..=rows {
            for c in 0..=cols {
                let x = c as f32 * cell_size - half_w;
                let z = r as f32 * cell_size - half_d;
                let y = height_fn(c, r);

                let u = c as f32 / cols as f32;
                let v = r as f32 / rows as f32;

                vertices.push(TerrainVertex {
                    position: [x, y, z],
                    uv: [u, v],
                    cell_flags: 0,
                });
            }
        }

        let num_indices = (cols * rows * 6) as usize;
        let mut indices = Vec::with_capacity(num_indices);
        let stride = cols + 1;

        for r in 0..rows {
            for c in 0..cols {
                let i0 = r * stride + c;
                let i1 = i0 + 1;
                let i2 = (r + 1) * stride + c;
                let i3 = i2 + 1;

                indices.push(i0);
                indices.push(i2);
                indices.push(i1);

                indices.push(i1);
                indices.push(i2);
                indices.push(i3);
            }
        }

        (vertices, indices)
    }

    pub fn create_grid<F>(
        device: &wgpu::Device,
        cols: u32,
        rows: u32,
        cell_size: f32,
        height_fn: F,
    ) -> Self
    where
        F: Fn(u32, u32) -> f32,
    {
        let (vertices, indices) = Self::generate_grid(cols, rows, cell_size, height_fn);
        Self::from_raw(device, "Terrain Grid", &vertices, &indices)
    }

    pub fn from_mesh_tag(
        device: &wgpu::Device,
        mesh: &mandrake_tag::MeshTag,
        cell_size: f32,
        media: Option<MediaSurface>,
        lod: Option<&MeshLod>,
    ) -> Self {
        let mesh_flags = media.map_or(0, |m| m.mesh_flags);
        let (vertices, indices, num_media_indices, occluder_indices) =
            landscape_geometry(mesh, cell_size, mesh_flags, lod);
        let mut padded = indices.clone();
        padded.resize(ripple::index_capacity(indices.len()), 0);
        let mut occluders_padded = occluder_indices.clone();
        occluders_padded.resize(
            occluder_indices.len() + 3 * ripple::SPARE_TRIANGLES as usize,
            0,
        );
        let depth = occluders_padded
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| OccluderDepth::corners(*t))
            .collect();
        let mut terrain = Self::from_raw_with_occluder_depth(
            device,
            "Terrain Grid from MeshTag",
            &vertices,
            &padded,
            &occluders_padded,
            depth,
        );
        terrain.num_indices = indices.len() as u32;
        terrain.num_occluder_vertices = occluder_indices.len() as u32;
        let used = occluder_indices.len() / 3;
        terrain.occluder_depth[used..].fill(OccluderDepth::UNUSED);
        terrain.occluders[3 * used..].fill(bytemuck::Zeroable::zeroed());
        terrain.num_media_indices = num_media_indices;
        terrain.cell_size = cell_size;
        terrain.half_w = cols_half(mesh, cell_size).0;
        terrain.half_d = cols_half(mesh, cell_size).1;
        terrain.ripple_cells = Some(ripple::RippleCells::new(mesh, mesh_flags));
        if let Some(surface) = media {
            terrain.media = Some(surface);
            let plan = media_write_runs(
                mesh,
                surface.mesh_flags,
                vertices.len(),
                &indices,
                &occluder_indices,
                MEDIA_WRITE_GAP,
            );
            terrain.media_vertices = plan.vertices;
            terrain.media_occluder_triangles = plan.occluder_triangles;
            terrain.media_vertex_runs = plan.vertex_runs;
            terrain.media_occluder_runs = plan.occluder_runs;
        }
        terrain.init_shadow_chunks(device, &indices, padded.len());
        terrain.install_slots(lod, indices, None);
        terrain
    }

    pub fn from_mesh_tag_detailed(
        device: &wgpu::Device,
        mesh: &mandrake_tag::MeshTag,
        cell_size: f32,
        media: Option<MediaSurface>,
        lod: Option<&MeshLod>,
        detail: Option<&crate::detail::LandscapeDetail>,
    ) -> Self {
        let Some(detail) = detail else {
            return Self::from_mesh_tag(device, mesh, cell_size, media, lod);
        };
        let mesh_flags = media.map_or(0, |m| m.mesh_flags);
        let geometry = crate::detail::detail_landscape_geometry(
            mesh,
            cell_size,
            mesh_flags,
            lod,
            &detail.table,
        );
        let n = geometry.vertices.len() as u32;
        let indices: Vec<u32> = (0..n).collect();
        let num_media_indices = geometry.num_media_triangles * 3;
        let mut occluder_depth = detail_occluder_depth(mesh, &geometry);
        let spare = 3 * ripple::SPARE_TRIANGLES as usize;
        let mut vertices = geometry.vertices.clone();
        vertices.resize(vertices.len() + spare, bytemuck::Zeroable::zeroed());
        let mut padded = indices.clone();
        padded.resize(ripple::index_capacity(indices.len()), 0);
        let mut occluder_indices = indices[num_media_indices as usize..].to_vec();
        let num_occluders = occluder_indices.len() as u32;
        occluder_indices.resize(occluder_indices.len() + spare, 0);
        occluder_depth.resize(occluder_indices.len() / 3, OccluderDepth::UNUSED);
        let mut terrain = Self::from_raw_with_occluder_depth(
            device,
            "Terrain Grid from MeshTag (detail)",
            &vertices,
            &padded,
            &occluder_indices,
            occluder_depth,
        );
        terrain.num_indices = n;
        terrain.num_occluder_vertices = num_occluders;
        terrain.num_media_indices = num_media_indices;
        terrain.cell_size = cell_size;
        (terrain.half_w, terrain.half_d) = cols_half(mesh, cell_size);
        terrain.ripple_cells = Some(ripple::RippleCells::new(mesh, mesh_flags));
        let vw = u32::from(mesh.cell_width) + 1;
        let mut sources: Vec<VertexSource> = geometry
            .corners
            .iter()
            .map(|c| match c.averaged {
                Some([a, b]) => VertexSource::Mean(a.1 * vw + a.0, b.1 * vw + b.0),
                None => VertexSource::Grid(c.row * vw + c.col),
            })
            .collect();
        sources.resize(vertices.len(), VertexSource::Grid(0));
        terrain.vertex_sources = Some(sources);
        terrain.init_detail_grid_tracking(mesh, cell_size, mesh_flags, n as usize);
        let mut attributes = detail.vertices(&geometry);
        attributes.resize(vertices.len(), bytemuck::Zeroable::zeroed());
        terrain.detail_buffer = Some(device.create_buffer_init(
            &wgpu::util::BufferInitDescriptor {
                label: Some("Terrain Detail Buffer"),
                contents: bytemuck::cast_slice(&attributes),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            },
        ));
        terrain.detail_vertices = attributes;
        if let Some(surface) = media {
            terrain.media = Some(surface);
            let plan = detail_media_plan(mesh, surface.mesh_flags, &geometry, &terrain);
            terrain.media_vertices = plan.0.vertices;
            terrain.media_occluder_triangles = plan.0.occluder_triangles;
            terrain.media_vertex_runs = plan.0.vertex_runs;
            terrain.media_occluder_runs = plan.0.occluder_runs;
            terrain.media_mids = plan.1;
        }
        terrain.init_shadow_chunks(device, &indices, padded.len());
        let state = ripple::DetailState {
            table: detail.table.clone(),
            entry_layers: detail.entry_layers.clone(),
        };
        terrain.install_slots(lod, indices, Some(state));
        terrain
    }

    pub fn from_tfl_detailed(
        device: &wgpu::Device,
        mesh: &mandrake_tag::MeshTag,
        cell_size: f32,
        detail: &crate::detail::LandscapeDetail,
        cell_filter: impl Fn(u32, u32) -> (bool, bool),
    ) -> Self {
        let geometry = crate::detail::detail_landscape_geometry_filtered(
            mesh,
            cell_size,
            0,
            &detail.table,
            cell_filter,
        );
        let n = geometry.vertices.len() as u32;
        let indices: Vec<u32> = (0..n).collect();
        let num_media_indices = geometry.num_media_triangles * 3;
        let occluder_indices = indices[num_media_indices as usize..].to_vec();
        let occluder_depth = detail_occluder_depth(mesh, &geometry);
        let mut terrain = Self::from_raw_with_occluder_depth(
            device,
            "TFL Landscape (detail)",
            &geometry.vertices,
            &indices,
            &occluder_indices,
            occluder_depth,
        );
        terrain.num_indices = n;
        terrain.num_occluder_vertices = occluder_indices.len() as u32;
        terrain.num_media_indices = num_media_indices;
        terrain.cell_size = cell_size;
        (terrain.half_w, terrain.half_d) = cols_half(mesh, cell_size);
        let vw = u32::from(mesh.cell_width) + 1;
        let sources: Vec<VertexSource> = geometry
            .corners
            .iter()
            .map(|c| match c.averaged {
                Some([a, b]) => VertexSource::Mean(a.1 * vw + a.0, b.1 * vw + b.0),
                None => VertexSource::Grid(c.row * vw + c.col),
            })
            .collect();
        terrain.vertex_sources = Some(sources);
        terrain.init_detail_grid_tracking(mesh, cell_size, 0, n as usize);
        terrain.cpu_drawn_indices = Some(indices.clone());
        let attributes = detail.vertices(&geometry);
        let empty_detail = [<crate::detail::DetailVertex as bytemuck::Zeroable>::zeroed(); 1];
        terrain.detail_buffer = Some(device.create_buffer_init(
            &wgpu::util::BufferInitDescriptor {
                label: Some("TFL Terrain Detail Buffer"),
                contents: bytemuck::cast_slice(if attributes.is_empty() {
                    &empty_detail
                } else {
                    &attributes[..]
                }),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            },
        ));
        terrain.detail_vertices = attributes;
        terrain.init_shadow_chunks(device, &indices, indices.len());
        terrain
    }
}
