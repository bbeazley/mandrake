use super::{ModelSubMesh, ModelVertex, TranslucentDrawList, TranslucentRun};
use crate::camera::Mat4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TranslucentTriangle {
    pub submesh: u32,
    pub indices: [u32; 3],
    pub positions: [[f32; 3]; 3],
}

impl TranslucentTriangle {
    pub fn collect(
        vertices: &[ModelVertex],
        indices: &[u32],
        submeshes: &[ModelSubMesh],
    ) -> Vec<Self> {
        let mut out = Vec::new();
        for (s, sub) in submeshes.iter().enumerate() {
            if !sub.translucent {
                continue;
            }
            let start = sub.index_offset as usize;
            let end = (start + sub.index_count as usize).min(indices.len());
            for &idx in indices[start.min(end)..end].as_chunks::<3>().0 {
                let pos = |i: u32| {
                    vertices
                        .get(i as usize)
                        .map_or([0.0; 3], |v: &ModelVertex| v.position)
                };
                out.push(Self {
                    submesh: s as u32,
                    indices: idx,
                    positions: [pos(idx[0]), pos(idx[1]), pos(idx[2])],
                });
            }
        }
        out
    }
}

pub fn sort_translucent_triangles<'a>(
    instances: impl IntoIterator<Item = ([[f32; 4]; 4], &'a [TranslucentTriangle])>,
    view: &Mat4,
) -> TranslucentDrawList {
    sort_triangles(instances, view, None)
}

pub fn sort_translucent_triangles_on_screen<'a>(
    instances: impl IntoIterator<Item = ([[f32; 4]; 4], &'a [TranslucentTriangle])>,
    view: &Mat4,
    view_proj: &Mat4,
) -> TranslucentDrawList {
    sort_triangles(instances, view, Some(view_proj))
}

#[derive(Clone, Copy)]
struct KeyedTriangle {
    key: f32,
    instance: usize,
    submesh: u32,
    indices: [u32; 3],
    bounds: Option<[f32; 4]>,
}

struct TriangleSortOut<'a> {
    keyed: &'a mut Vec<KeyedTriangle>,
    order: &'a mut Vec<u64>,
    indices: &'a mut Vec<u32>,
    runs: &'a mut Vec<TranslucentRun>,
    keys: &'a mut Vec<f32>,
    bounds: &'a mut Vec<Option<[f32; 4]>>,
}

fn sort_triangles_into<'a>(
    instances: impl IntoIterator<Item = ([[f32; 4]; 4], &'a [TranslucentTriangle])>,
    view: &Mat4,
    view_proj: Option<&Mat4>,
    out: &mut TriangleSortOut<'_>,
) {
    out.keyed.clear();
    for (i, (model_matrix, tris)) in instances.into_iter().enumerate() {
        if tris.is_empty() {
            continue;
        }
        let model = Mat4 { cols: model_matrix };
        let model_view = view.mul_mat4(&model);
        let model_view_proj = view_proj.map(|vp| vp.mul_mat4(&model));
        let c = model_view.cols;
        let distance = |p: [f32; 3]| -(c[0][2] * p[0] + c[1][2] * p[1] + c[2][2] * p[2] + c[3][2]);
        for tri in tris {
            let key = tri
                .positions
                .iter()
                .map(|&p| distance(p))
                .fold(f32::NEG_INFINITY, f32::max);
            let tri_bounds = model_view_proj
                .as_ref()
                .and_then(|mvp| crate::billboard::ndc_rect(mvp, tri.positions));
            out.keyed.push(KeyedTriangle {
                key,
                instance: i,
                submesh: tri.submesh,
                indices: tri.indices,
                bounds: tri_bounds,
            });
        }
    }
    out.order.clear();
    out.order.reserve(out.keyed.len());
    for (n, k) in out.keyed.iter().enumerate() {
        let bits = k.key.to_bits();
        let ascending = if bits >> 31 == 1 {
            !bits
        } else {
            bits | 1 << 31
        };
        out.order.push((u64::from(!ascending) << 32) | n as u64);
    }
    out.order.sort_unstable();

    out.indices.clear();
    out.indices.reserve(out.keyed.len() * 3);
    out.runs.clear();
    out.keys.clear();
    out.keys.reserve(out.keyed.len());
    out.bounds.clear();
    if view_proj.is_some() {
        out.bounds.reserve(out.keyed.len());
    }
    for &n in out.order.iter() {
        let entry = out.keyed[(n & 0xffff_ffff) as usize];
        out.keys.push(entry.key);
        if view_proj.is_some() {
            out.bounds.push(entry.bounds);
        }
        let start = out.indices.len() as u32;
        out.indices.extend_from_slice(&entry.indices);
        let submesh = entry.submesh as usize;
        match out.runs.last_mut() {
            Some(run) if run.instance == entry.instance && run.submesh == submesh => {
                run.indices.end = start + 3;
            }
            _ => out.runs.push(TranslucentRun {
                instance: entry.instance,
                submesh,
                indices: start..start + 3,
            }),
        }
    }
}

fn sort_triangles<'a>(
    instances: impl IntoIterator<Item = ([[f32; 4]; 4], &'a [TranslucentTriangle])>,
    view: &Mat4,
    view_proj: Option<&Mat4>,
) -> TranslucentDrawList {
    let mut keyed = Vec::new();
    let mut order = Vec::new();
    let mut list = TranslucentDrawList {
        indices: Vec::new(),
        runs: Vec::new(),
        keys: Vec::new(),
        bounds: Vec::new(),
        view_proj: view_proj.copied(),
    };
    sort_triangles_into(
        instances,
        view,
        view_proj,
        &mut TriangleSortOut {
            keyed: &mut keyed,
            order: &mut order,
            indices: &mut list.indices,
            runs: &mut list.runs,
            keys: &mut list.keys,
            bounds: &mut list.bounds,
        },
    );
    list
}

pub struct TranslucentBatch {
    pub(super) index_buffer: crate::gpu_buf::GrowableGpuBuffer<u32>,
    pub(super) runs: Vec<TranslucentRun>,
    pub(super) keys: Vec<f32>,
    bounds: Vec<Option<[f32; 4]>>,
    view_proj: Option<Mat4>,
    keyed_scratch: Vec<KeyedTriangle>,
    order_scratch: Vec<u64>,
    indices_scratch: Vec<u32>,
}

impl TranslucentBatch {
    const INITIAL_CAPACITY: usize = 1024;

    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            index_buffer: crate::gpu_buf::GrowableGpuBuffer::with_capacity(
                device,
                Self::INITIAL_CAPACITY,
                Self::INITIAL_CAPACITY,
                wgpu::BufferUsages::INDEX,
                "Translucent Model Index Buffer",
            ),
            runs: Vec::new(),
            keys: Vec::new(),
            bounds: Vec::new(),
            view_proj: None,
            keyed_scratch: Vec::new(),
            order_scratch: Vec::new(),
            indices_scratch: Vec::new(),
        }
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        list: TranslucentDrawList,
    ) {
        self.index_buffer.upload(device, queue, &list.indices);
        self.runs = list.runs;
        self.keys = list.keys;
        self.bounds = list.bounds;
        self.view_proj = list.view_proj;
    }

    pub fn prepare_sorted<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: impl IntoIterator<Item = ([[f32; 4]; 4], &'a [TranslucentTriangle])>,
        view: &Mat4,
    ) {
        self.prepare_sorted_inner(device, queue, instances, view, None);
    }

    pub fn prepare_sorted_on_screen<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: impl IntoIterator<Item = ([[f32; 4]; 4], &'a [TranslucentTriangle])>,
        view: &Mat4,
        view_proj: &Mat4,
    ) {
        self.prepare_sorted_inner(device, queue, instances, view, Some(view_proj));
    }

    fn prepare_sorted_inner<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: impl IntoIterator<Item = ([[f32; 4]; 4], &'a [TranslucentTriangle])>,
        view: &Mat4,
        view_proj: Option<&Mat4>,
    ) {
        sort_triangles_into(
            instances,
            view,
            view_proj,
            &mut TriangleSortOut {
                keyed: &mut self.keyed_scratch,
                order: &mut self.order_scratch,
                indices: &mut self.indices_scratch,
                runs: &mut self.runs,
                keys: &mut self.keys,
                bounds: &mut self.bounds,
            },
        );
        self.view_proj = view_proj.copied();
        self.index_buffer
            .upload(device, queue, &self.indices_scratch);
    }

    pub fn keys(&self) -> &[f32] {
        &self.keys
    }

    pub fn view_proj(&self) -> Option<&Mat4> {
        self.view_proj.as_ref()
    }

    pub fn screen_bounds(&self, triangles: core::ops::Range<u32>) -> Option<[f32; 4]> {
        let rects = self
            .bounds
            .get(triangles.start as usize..triangles.end as usize)?;
        let mut out = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for r in rects {
            let r = (*r)?;
            out = [
                out[0].min(r[0]),
                out[1].min(r[1]),
                out[2].max(r[2]),
                out[3].max(r[3]),
            ];
        }
        Some(out)
    }

    pub fn runs(&self) -> &[TranslucentRun] {
        &self.runs
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReflectionRun {
    pub instance: usize,
    pub submesh: usize,
    pub vertices: core::ops::Range<u32>,
}

pub struct ReflectionBatch {
    pub(super) vertex_buffer: crate::gpu_buf::GrowableGpuBuffer<ModelVertex>,
    vertices: Vec<ModelVertex>,
    pub(super) runs: Vec<ReflectionRun>,
    keys: Vec<f32>,
}

impl ReflectionBatch {
    const INITIAL_CAPACITY: usize = 768;

    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            vertex_buffer: crate::gpu_buf::GrowableGpuBuffer::with_capacity(
                device,
                Self::INITIAL_CAPACITY,
                Self::INITIAL_CAPACITY,
                wgpu::BufferUsages::VERTEX,
                "Model Reflection Vertex Buffer",
            ),
            vertices: Vec::new(),
            runs: Vec::new(),
            keys: Vec::new(),
        }
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        triangles: &[crate::model_surfaces::ReflectionTriangle],
    ) {
        self.vertices.clear();
        self.vertices.reserve(triangles.len() * 3);
        self.runs.clear();
        self.keys.clear();
        self.keys.reserve(triangles.len());
        for (k, t) in triangles.iter().enumerate() {
            self.vertices.extend_from_slice(&t.vertices);
            self.keys.push(t.key);
            let start = 3 * k as u32;
            match self.runs.last_mut() {
                Some(r) if r.instance == t.instance && r.submesh == t.submesh as usize => {
                    r.vertices.end = start + 3;
                }
                _ => self.runs.push(ReflectionRun {
                    instance: t.instance,
                    submesh: t.submesh as usize,
                    vertices: start..start + 3,
                }),
            }
        }
        self.vertex_buffer.upload(device, queue, &self.vertices);
    }

    pub fn keys(&self) -> &[f32] {
        &self.keys
    }
}
