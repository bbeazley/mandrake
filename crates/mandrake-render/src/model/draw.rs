use super::{
    CachedModelBundle, CachedModelEntry, ModelMesh, ModelRenderer, ModelSubMesh, ReflectionBatch,
    TranslucentBatch, coalesced_opaque_submesh_runs,
};
use std::sync::Mutex;

#[derive(Default)]
pub struct TrianglePassState {
    scene_bound: bool,
    index_bound: bool,
    model: Option<usize>,
}

impl TrianglePassState {
    pub fn scene_to_bind<'a>(&mut self, scene: &'a wgpu::BindGroup) -> Option<&'a wgpu::BindGroup> {
        (!core::mem::replace(&mut self.scene_bound, true)).then_some(scene)
    }
}

pub struct SpriteTriangleDraw<'a, 'b> {
    pub scene_bind_group: &'a wgpu::BindGroup,
    pub batch: &'a TranslucentBatch,
    pub instances: &'b [(&'a wgpu::BindGroup, &'a ModelMesh)],
    pub triangles: core::ops::Range<u32>,
    pub state: &'b mut TrianglePassState,
    pub only_translucent: bool,
}

pub struct TflOpaqueBatchDraw<'a, 'b> {
    pub device: Option<&'b wgpu::Device>,
    pub scene_bind_group: &'a wgpu::BindGroup,
    pub batch: &'a TranslucentBatch,
    pub instances: &'b [(&'a wgpu::BindGroup, &'a ModelMesh)],
    pub opaque_fallback: &'b [(&'a wgpu::BindGroup, &'a ModelMesh)],
    pub target_format: wgpu::TextureFormat,
}

struct BatchTriangleDraw<'a, 'b> {
    scene_bind_group: &'a wgpu::BindGroup,
    batch: &'a TranslucentBatch,
    instances: &'b [(&'a wgpu::BindGroup, &'a ModelMesh)],
    triangles: core::ops::Range<u32>,
    state: &'b mut TrianglePassState,
}

struct ModelBundleTarget<'a> {
    pipeline: &'a wgpu::RenderPipeline,
    color_format: wgpu::TextureFormat,
    cache_slot: &'a Mutex<Option<CachedModelBundle>>,
    label: &'a str,
}

impl ModelRenderer {
    pub fn render_translucent<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        texture_bind_group: Option<&'a wgpu::BindGroup>,
        model_bind_group: Option<&'a wgpu::BindGroup>,
        mesh: &'a ModelMesh,
    ) {
        if !mesh.has_translucent() {
            return;
        }
        render_pass.set_pipeline(&self.translucent_pipeline);
        render_pass.set_bind_group(0, scene_bind_group, &[]);
        render_pass.set_bind_group(
            2,
            model_bind_group.unwrap_or(&self.default_model_bind_group),
            &[],
        );
        let fallback_tex_bg = texture_bind_group
            .or(mesh.texture_bind_group.as_ref())
            .unwrap_or(&self.default_texture_bind_group);
        render_pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
        render_pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for sub in mesh
            .submeshes
            .iter()
            .filter(|s| s.translucent && s.index_count > 0)
        {
            let sub_tex_bg = sub.texture_bind_group.as_ref().unwrap_or(fallback_tex_bg);
            render_pass.set_bind_group(1, sub_tex_bg, &[]);
            render_pass.draw_indexed(
                sub.index_offset..(sub.index_offset + sub.index_count),
                0,
                0..1,
            );
        }
    }

    pub fn render_translucent_sorted<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        batch: &'a TranslucentBatch,
        instances: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
    ) {
        let count = batch.keys.len() as u32;
        self.render_translucent_triangles(
            render_pass,
            scene_bind_group,
            batch,
            instances,
            0..count,
        );
    }

    pub fn render_translucent_triangles<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        batch: &'a TranslucentBatch,
        instances: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
        triangles: core::ops::Range<u32>,
    ) {
        let mut state = TrianglePassState::default();
        self.render_batch_triangles(
            &self.translucent_pipeline,
            render_pass,
            BatchTriangleDraw {
                scene_bind_group,
                batch,
                instances,
                triangles,
                state: &mut state,
            },
        );
    }

    pub fn render_sprite_triangles<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        batch: &'a TranslucentBatch,
        instances: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
        triangles: core::ops::Range<u32>,
        state: &mut TrianglePassState,
    ) {
        self.draw_sprite_triangles(
            render_pass,
            SpriteTriangleDraw {
                scene_bind_group,
                batch,
                instances,
                triangles,
                state,
                only_translucent: false,
            },
        );
    }

    pub fn draw_sprite_triangles<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        draw: SpriteTriangleDraw<'a, '_>,
    ) {
        let only_translucent = draw.only_translucent;
        self.render_batch_triangles_filtered(
            &self.translucent_pipeline,
            Some(&self.keyed_pipeline),
            render_pass,
            BatchTriangleDraw {
                scene_bind_group: draw.scene_bind_group,
                batch: draw.batch,
                instances: draw.instances,
                triangles: draw.triangles,
                state: draw.state,
            },
            |sub| !only_translucent || sub.translucent,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_sprite_triangles_filtered<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        batch: &'a TranslucentBatch,
        instances: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
        triangles: core::ops::Range<u32>,
        state: &mut TrianglePassState,
        only_translucent: bool,
    ) {
        self.draw_sprite_triangles(
            render_pass,
            SpriteTriangleDraw {
                scene_bind_group,
                batch,
                instances,
                triangles,
                state,
                only_translucent,
            },
        );
    }

    pub fn render_category2<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        batch: &'a TranslucentBatch,
        instances: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
    ) {
        let count = batch.keys.len() as u32;
        let mut state = TrianglePassState::default();
        self.render_batch_triangles(
            &self.category2_pipeline,
            render_pass,
            BatchTriangleDraw {
                scene_bind_group,
                batch,
                instances,
                triangles: 0..count,
                state: &mut state,
            },
        );
    }

    pub fn render_category2_depth<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        batch: &'a TranslucentBatch,
        instances: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
    ) {
        let count = batch.keys.len() as u32;
        let mut state = TrianglePassState::default();
        self.render_batch_triangles_filtered(
            &self.depth_only_pipeline,
            None,
            render_pass,
            BatchTriangleDraw {
                scene_bind_group,
                batch,
                instances,
                triangles: 0..count,
                state: &mut state,
            },
            |_| true,
        );
    }

    fn batch_has_opaque_runs(
        batch: &TranslucentBatch,
        instances: &[(&wgpu::BindGroup, &ModelMesh)],
    ) -> bool {
        batch.runs.iter().any(|run| {
            !run.indices.is_empty()
                && instances
                    .get(run.instance)
                    .and_then(|(_, mesh)| mesh.submeshes.get(run.submesh))
                    .is_some_and(|sub| !sub.translucent && !sub.category2)
        })
    }

    pub fn render_tfl_opaque_triangles<'a>(
        &'a self,
        device: Option<&wgpu::Device>,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        batch: &'a TranslucentBatch,
        instances: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
        opaque_fallback: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
    ) {
        if Self::batch_has_opaque_runs(batch, instances) {
            let count = batch.keys.len() as u32;
            let mut state = TrianglePassState::default();
            self.render_batch_triangles_filtered(
                &self.tfl_opaque_pipeline,
                None,
                render_pass,
                BatchTriangleDraw {
                    scene_bind_group,
                    batch,
                    instances,
                    triangles: 0..count,
                    state: &mut state,
                },
                |sub| !sub.translucent && !sub.category2,
            );
        } else {
            self.render_opaque_batch(device, render_pass, scene_bind_group, opaque_fallback);
        }
    }

    pub fn render_tfl_opaque_keyed_depth<'a>(
        &'a self,
        device: Option<&wgpu::Device>,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        batch: &'a TranslucentBatch,
        instances: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
        opaque_fallback: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
    ) {
        self.draw_tfl_opaque_keyed_depth(
            render_pass,
            TflOpaqueBatchDraw {
                device,
                scene_bind_group,
                batch,
                instances,
                opaque_fallback,
                target_format: self.target_format,
            },
        );
    }

    pub fn draw_tfl_opaque_keyed_depth<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        draw: TflOpaqueBatchDraw<'a, '_>,
    ) {
        if Self::batch_has_opaque_runs(draw.batch, draw.instances) {
            let (depth_only, keyed_depth_only) = self
                .depth_only_pipelines_for_format(draw.target_format)
                .unwrap_or((&self.depth_only_pipeline, &self.keyed_depth_only_pipeline));
            let count = draw.batch.keys.len() as u32;
            let mut state = TrianglePassState::default();
            self.render_batch_triangles_filtered(
                depth_only,
                Some(keyed_depth_only),
                render_pass,
                BatchTriangleDraw {
                    scene_bind_group: draw.scene_bind_group,
                    batch: draw.batch,
                    instances: draw.instances,
                    triangles: 0..count,
                    state: &mut state,
                },
                |sub| !sub.translucent && !sub.category2,
            );
        } else {
            self.render_depth_only_batch_for_format(
                draw.device,
                render_pass,
                draw.scene_bind_group,
                draw.opaque_fallback,
                draw.target_format,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_tfl_opaque_keyed_depth_for_format<'a>(
        &'a self,
        device: Option<&wgpu::Device>,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        batch: &'a TranslucentBatch,
        instances: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
        opaque_fallback: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
        target_format: wgpu::TextureFormat,
    ) {
        self.draw_tfl_opaque_keyed_depth(
            render_pass,
            TflOpaqueBatchDraw {
                device,
                scene_bind_group,
                batch,
                instances,
                opaque_fallback,
                target_format,
            },
        );
    }

    pub fn render_reflection_triangles<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        batch: &'a ReflectionBatch,
        instances: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
        triangles: core::ops::Range<u32>,
        soft_edge: Option<&'a wgpu::BindGroup>,
    ) {
        let (lo, hi) = (triangles.start * 3, triangles.end * 3);
        if batch.runs.is_empty() || lo >= hi {
            return;
        }
        match soft_edge {
            Some(edge) => {
                render_pass.set_pipeline(&self.soft_reflection_pipeline);
                render_pass.set_bind_group(3, edge, &[]);
            }
            None => render_pass.set_pipeline(&self.reflection_pipeline),
        }
        let Some(vb) = batch.vertex_buffer.buffer() else {
            return;
        };
        render_pass.set_bind_group(0, scene_bind_group, &[]);
        render_pass.set_vertex_buffer(0, vb.slice(..));
        let mut bound_instance = None;
        for run in &batch.runs {
            let vertices = run.vertices.start.max(lo)..run.vertices.end.min(hi);
            if vertices.is_empty() {
                continue;
            }
            let Some(&(bind_group, mesh)) = instances.get(run.instance) else {
                continue;
            };
            if bound_instance != Some(run.instance) {
                render_pass.set_bind_group(2, bind_group, &[]);
                bound_instance = Some(run.instance);
            }
            let tex_bg = mesh
                .submeshes
                .get(run.submesh)
                .and_then(|s| s.texture_bind_group.as_ref())
                .or(mesh.texture_bind_group.as_ref())
                .unwrap_or(&self.default_texture_bind_group);
            render_pass.set_bind_group(1, tex_bg, &[]);
            render_pass.draw(vertices, 0..1);
        }
    }

    fn render_batch_triangles<'a>(
        &'a self,
        pipeline: &'a wgpu::RenderPipeline,
        render_pass: &mut wgpu::RenderPass<'a>,
        draw: BatchTriangleDraw<'a, '_>,
    ) {
        let keyed =
            core::ptr::eq(pipeline, &self.translucent_pipeline).then_some(&self.keyed_pipeline);
        self.render_batch_triangles_filtered(pipeline, keyed, render_pass, draw, |_| true);
    }

    fn render_batch_triangles_filtered<'a>(
        &'a self,
        pipeline: &'a wgpu::RenderPipeline,
        keyed_override: Option<&'a wgpu::RenderPipeline>,
        render_pass: &mut wgpu::RenderPass<'a>,
        draw: BatchTriangleDraw<'a, '_>,
        mut filter: impl FnMut(&ModelSubMesh) -> bool,
    ) {
        let (lo, hi) = (draw.triangles.start * 3, draw.triangles.end * 3);
        if draw.batch.runs.is_empty() || lo >= hi {
            return;
        }
        let mut bound_pipeline: Option<&wgpu::RenderPipeline> = None;
        let mut bound_vertices: Option<&wgpu::Buffer> = None;
        let mut bound_texture: Option<&wgpu::BindGroup> = None;
        let first = draw.batch.runs.partition_point(|run| run.indices.end <= lo);
        for run in draw.batch.runs[first..]
            .iter()
            .take_while(|run| run.indices.start < hi)
        {
            let indices = run.indices.start.max(lo)..run.indices.end.min(hi);
            if indices.is_empty() {
                continue;
            }
            let Some(&(model_bind_group, mesh)) = draw.instances.get(run.instance) else {
                continue;
            };
            let Some(sub) = mesh.submeshes.get(run.submesh) else {
                continue;
            };
            if !filter(sub) {
                continue;
            }
            if !draw.state.scene_bound {
                render_pass.set_bind_group(0, draw.scene_bind_group, &[]);
                draw.state.scene_bound = true;
            }
            if !draw.state.index_bound {
                let Some(ib) = draw.batch.index_buffer.buffer() else {
                    return;
                };
                render_pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                draw.state.index_bound = true;
            }
            let (want, keys) = match (keyed_override, &mesh.depth_keys) {
                (Some(keyed), Some(keys)) => (keyed, Some(keys)),
                _ => (pipeline, None),
            };
            if !bound_pipeline.is_some_and(|p| core::ptr::eq(p, want)) {
                render_pass.set_pipeline(want);
                bound_pipeline = Some(want);
            }
            if draw.state.model != Some(run.instance) {
                render_pass.set_bind_group(2, model_bind_group, &[]);
                draw.state.model = Some(run.instance);
            }
            if !bound_vertices.is_some_and(|b| core::ptr::eq(b, &mesh.vertex_buffer)) {
                render_pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                if let Some(keys) = keys {
                    render_pass.set_vertex_buffer(1, keys.slice(..));
                }
                bound_vertices = Some(&mesh.vertex_buffer);
            }
            let tex_bg = sub
                .texture_bind_group
                .as_ref()
                .or(mesh.texture_bind_group.as_ref())
                .unwrap_or(&self.default_texture_bind_group);
            if !bound_texture.is_some_and(|b| core::ptr::eq(b, tex_bg)) {
                render_pass.set_bind_group(1, tex_bg, &[]);
                bound_texture = Some(tex_bg);
            }
            render_pass.draw_indexed(indices, 0, 0..1);
        }
    }

    pub fn render<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        texture_bind_group: Option<&'a wgpu::BindGroup>,
        model_bind_group: Option<&'a wgpu::BindGroup>,
        mesh: &'a ModelMesh,
    ) {
        self.render_opaque_with(
            &self.pipeline,
            render_pass,
            scene_bind_group,
            texture_bind_group,
            model_bind_group,
            mesh,
        );
    }

    pub fn render_depth_only<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        texture_bind_group: Option<&'a wgpu::BindGroup>,
        model_bind_group: Option<&'a wgpu::BindGroup>,
        mesh: &'a ModelMesh,
    ) {
        self.render_opaque_with(
            &self.depth_only_pipeline,
            render_pass,
            scene_bind_group,
            texture_bind_group,
            model_bind_group,
            mesh,
        );
    }

    pub fn render_opaque_batch(
        &self,
        device: Option<&wgpu::Device>,
        render_pass: &mut wgpu::RenderPass<'_>,
        scene_bind_group: &wgpu::BindGroup,
        models: &[(&wgpu::BindGroup, &ModelMesh)],
    ) {
        self.render_batch_with(
            device,
            &ModelBundleTarget {
                pipeline: &self.pipeline,
                color_format: self.target_format,
                cache_slot: &self.opaque_bundle,
                label: "Opaque Models Bundle",
            },
            render_pass,
            scene_bind_group,
            models,
        );
    }

    pub fn render_depth_only_batch(
        &self,
        device: Option<&wgpu::Device>,
        render_pass: &mut wgpu::RenderPass<'_>,
        scene_bind_group: &wgpu::BindGroup,
        models: &[(&wgpu::BindGroup, &ModelMesh)],
    ) {
        self.render_depth_only_batch_for_format(
            device,
            render_pass,
            scene_bind_group,
            models,
            self.target_format,
        );
    }

    pub fn render_depth_only_batch_for_format(
        &self,
        device: Option<&wgpu::Device>,
        render_pass: &mut wgpu::RenderPass<'_>,
        scene_bind_group: &wgpu::BindGroup,
        models: &[(&wgpu::BindGroup, &ModelMesh)],
        target_format: wgpu::TextureFormat,
    ) {
        let (pipeline, color_format) = match self.depth_only_pipelines_for_format(target_format) {
            Some((pipeline, _)) => (pipeline, target_format),
            None => (&self.depth_only_pipeline, self.target_format),
        };
        self.render_batch_with(
            device,
            &ModelBundleTarget {
                pipeline,
                color_format,
                cache_slot: &self.depth_only_bundle,
                label: "Depth-Only Models Bundle",
            },
            render_pass,
            scene_bind_group,
            models,
        );
    }

    fn render_batch_with(
        &self,
        device: Option<&wgpu::Device>,
        target: &ModelBundleTarget<'_>,
        render_pass: &mut wgpu::RenderPass<'_>,
        scene_bind_group: &wgpu::BindGroup,
        models: &[(&wgpu::BindGroup, &ModelMesh)],
    ) {
        if models.is_empty() {
            return;
        }
        if let Some(device) = device {
            let mut guard = target.cache_slot.lock().unwrap_or_else(|e| e.into_inner());
            let matches = guard.as_ref().is_some_and(|cached| {
                if cached.color_format != target.color_format
                    || cached.scene_bg != *scene_bind_group
                    || cached.entries.len() != models.len()
                {
                    return false;
                }
                cached
                    .entries
                    .iter()
                    .zip(models.iter())
                    .all(|(entry, &(bg, mesh))| {
                        if entry.model_bg != *bg || entry.mesh_id != mesh.id {
                            return false;
                        }
                        let fallback_tex_bg = mesh
                            .texture_bind_group
                            .as_ref()
                            .unwrap_or(&self.default_texture_bind_group);
                        let mut idx = 0usize;
                        let mut ok = true;
                        coalesced_opaque_submesh_runs(mesh, fallback_tex_bg, |tex_bg, _| {
                            if entry.submesh_bgs.get(idx) != Some(tex_bg) {
                                ok = false;
                            }
                            idx += 1;
                        });
                        ok && idx == entry.submesh_bgs.len()
                    })
            });
            if !matches {
                let mut bundle_encoder =
                    device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
                        label: Some(target.label),
                        color_formats: &[Some(target.color_format)],
                        depth_stencil: self.depth_format.map(|format| {
                            wgpu::RenderBundleDepthStencil {
                                format,
                                depth_read_only: false,
                                stencil_read_only: true,
                            }
                        }),
                        sample_count: 1,
                        multiview: None,
                    });
                bundle_encoder.set_pipeline(target.pipeline);
                bundle_encoder.set_bind_group(0, scene_bind_group, &[]);
                let mut entries = Vec::with_capacity(models.len());
                let mut bound_mesh_id: Option<u64> = None;
                let mut bound_tex_bg: Option<&wgpu::BindGroup> = None;
                let mut bound_model_bg: Option<&wgpu::BindGroup> = None;
                for &(model_bg, mesh) in models {
                    let fallback_tex_bg = mesh
                        .texture_bind_group
                        .as_ref()
                        .unwrap_or(&self.default_texture_bind_group);
                    let mut submesh_bgs = Vec::new();
                    if mesh.num_indices > 0 {
                        if bound_model_bg != Some(model_bg) {
                            bundle_encoder.set_bind_group(2, model_bg, &[]);
                            bound_model_bg = Some(model_bg);
                        }
                        if bound_mesh_id != Some(mesh.id) {
                            bundle_encoder.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                            bundle_encoder.set_index_buffer(
                                mesh.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            bound_mesh_id = Some(mesh.id);
                        }
                        coalesced_opaque_submesh_runs(mesh, fallback_tex_bg, |tex_bg, range| {
                            if bound_tex_bg != Some(tex_bg) {
                                bundle_encoder.set_bind_group(1, tex_bg, &[]);
                                bound_tex_bg = Some(tex_bg);
                            }
                            bundle_encoder.draw_indexed(range, 0, 0..1);
                            submesh_bgs.push(tex_bg.clone());
                        });
                    }
                    entries.push(CachedModelEntry {
                        model_bg: model_bg.clone(),
                        mesh_id: mesh.id,
                        submesh_bgs,
                    });
                }
                let bundle = bundle_encoder.finish(&wgpu::RenderBundleDescriptor {
                    label: Some(target.label),
                });
                *guard = Some(CachedModelBundle {
                    color_format: target.color_format,
                    scene_bg: scene_bind_group.clone(),
                    entries,
                    bundle,
                });
            }
            if let Some(cached) = guard.as_ref() {
                render_pass.execute_bundles(core::iter::once(&cached.bundle));
            }
            return;
        }
        render_pass.set_pipeline(target.pipeline);
        render_pass.set_bind_group(0, scene_bind_group, &[]);
        let mut bound_mesh_id: Option<u64> = None;
        let mut bound_tex_bg: Option<&wgpu::BindGroup> = None;
        let mut bound_model_bg: Option<&wgpu::BindGroup> = None;
        for &(model_bg, mesh) in models {
            if mesh.num_indices == 0 {
                continue;
            }
            if bound_model_bg != Some(model_bg) {
                render_pass.set_bind_group(2, model_bg, &[]);
                bound_model_bg = Some(model_bg);
            }
            if bound_mesh_id != Some(mesh.id) {
                render_pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                bound_mesh_id = Some(mesh.id);
            }
            let fallback_tex_bg = mesh
                .texture_bind_group
                .as_ref()
                .unwrap_or(&self.default_texture_bind_group);
            coalesced_opaque_submesh_runs(mesh, fallback_tex_bg, |tex_bg, range| {
                if bound_tex_bg != Some(tex_bg) {
                    render_pass.set_bind_group(1, tex_bg, &[]);
                    bound_tex_bg = Some(tex_bg);
                }
                render_pass.draw_indexed(range, 0, 0..1);
            });
        }
    }

    fn render_opaque_with<'a>(
        &'a self,
        pipeline: &'a wgpu::RenderPipeline,
        render_pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        texture_bind_group: Option<&'a wgpu::BindGroup>,
        model_bind_group: Option<&'a wgpu::BindGroup>,
        mesh: &'a ModelMesh,
    ) {
        if mesh.num_indices == 0 {
            return;
        }

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, scene_bind_group, &[]);
        let model_bg = model_bind_group.unwrap_or(&self.default_model_bind_group);
        render_pass.set_bind_group(2, model_bg, &[]);

        let fallback_tex_bg = texture_bind_group
            .or(mesh.texture_bind_group.as_ref())
            .unwrap_or(&self.default_texture_bind_group);

        if mesh.submeshes.is_empty() {
            render_pass.set_bind_group(1, fallback_tex_bg, &[]);
            mesh.draw(render_pass);
        } else {
            render_pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
            render_pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            coalesced_opaque_submesh_runs(mesh, fallback_tex_bg, |tex_bg, range| {
                render_pass.set_bind_group(1, tex_bg, &[]);
                render_pass.draw_indexed(range, 0, 0..1);
            });
        }
    }
}
