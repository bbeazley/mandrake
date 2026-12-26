use crate::vertex::{OccluderVertex, TerrainVertex};

pub(super) const EMPTY_OCCLUDER: [OccluderVertex; 1] = [OccluderVertex {
    position: [0.0; 3],
    depth: [[0.0; 3]; crate::vertex::OCCLUDER_DEPTH_POINTS],
}];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DepthPoint {
    Vertex(u32),
    Fixed([f32; 3]),
}

#[derive(Clone, Debug, PartialEq)]
pub struct OccluderDepth(pub Vec<DepthPoint>);

impl OccluderDepth {
    pub fn corners(tri: [u32; 3]) -> Self {
        Self(tri.map(DepthPoint::Vertex).to_vec())
    }

    pub const UNUSED: Self = Self(Vec::new());
}

pub(super) fn move_occluder_triangles(
    vertices: &[TerrainVertex],
    indices: &[u32],
    depth: &[OccluderDepth],
    triangles: &[u32],
    occluders: &mut [OccluderVertex],
) {
    move_occluder_triangles_inner(vertices, indices, depth, triangles, occluders, None);
}

pub(super) fn move_occluder_triangles_tracked(
    vertices: &[TerrainVertex],
    indices: &[u32],
    depth: &[OccluderDepth],
    triangles: &[u32],
    occluders: &mut [OccluderVertex],
    changed: &mut Vec<u32>,
) {
    move_occluder_triangles_inner(
        vertices,
        indices,
        depth,
        triangles,
        occluders,
        Some(changed),
    );
}

fn move_occluder_triangles_inner(
    vertices: &[TerrainVertex],
    indices: &[u32],
    depth: &[OccluderDepth],
    triangles: &[u32],
    occluders: &mut [OccluderVertex],
    mut changed: Option<&mut Vec<u32>>,
) {
    let position = |i: u32| vertices.get(i as usize).map_or([0.0; 3], |v| v.position);
    let mut points = Vec::with_capacity(crate::vertex::OCCLUDER_DEPTH_POINTS);
    let zeroed: [OccluderVertex; 3] = [bytemuck::Zeroable::zeroed(); 3];
    for &t in triangles {
        let t_usize = t as usize;
        let corners = if depth[t_usize].0.is_empty() {
            zeroed
        } else {
            let tri = &indices[t_usize * 3..t_usize * 3 + 3];
            points.clear();
            points.extend(depth[t_usize].0.iter().map(|p| match *p {
                DepthPoint::Vertex(i) => position(i),
                DepthPoint::Fixed(p) => p,
            }));
            OccluderVertex::with_depth(
                [position(tri[0]), position(tri[1]), position(tri[2])],
                &points,
            )
        };
        let slot = &mut occluders[t_usize * 3..t_usize * 3 + 3];
        if bytemuck::cast_slice::<_, u8>(slot) != bytemuck::cast_slice::<_, u8>(&corners) {
            slot.copy_from_slice(&corners);
            if let Some(out) = changed.as_deref_mut() {
                out.push(t);
            }
        }
    }
}
