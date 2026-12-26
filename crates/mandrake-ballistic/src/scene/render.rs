use mandrake_m3_render::{M3InstancedBatch, M3ModelUniforms, M3StaticSkmd};
use mandrake_render::{PointLight, SceneUniforms};
use mandrake_tag::mesh::MarkerPaletteEntry;

use crate::camera::EditorCamera;
use crate::overlays::{
    GridOverlayKind, MarkerDisplayMode, MarkerOverlayInput, ViewportDisplayOptions,
    build_grid_wireframe_lines, build_marker_overlay_lines, build_terrain_type_triangles,
};

use super::BallisticMeshScene;

#[derive(Clone, Copy)]
struct ModelDrawEntry {
    skmd_idx: usize,
    part_idx: usize,
    uniforms: M3ModelUniforms,
}

#[derive(Clone, Copy)]
pub(super) struct BatchSpec {
    skmd_idx: usize,
    part_idx: usize,
    start: u32,
    end: u32,
}

fn pack_batches(
    entries: &mut [ModelDrawEntry],
    uniforms_out: &mut Vec<M3ModelUniforms>,
    specs_out: &mut Vec<BatchSpec>,
) {
    entries.sort_by_key(|e| (e.skmd_idx, e.part_idx));
    for entry in entries.iter() {
        let idx = uniforms_out.len() as u32;
        uniforms_out.push(entry.uniforms);
        if let Some(last) = specs_out.last_mut()
            && last.skmd_idx == entry.skmd_idx
            && last.part_idx == entry.part_idx
            && last.end == idx
        {
            last.end = idx + 1;
        } else {
            specs_out.push(BatchSpec {
                skmd_idx: entry.skmd_idx,
                part_idx: entry.part_idx,
                start: idx,
                end: idx + 1,
            });
        }
    }
}

fn resolve_batches<'a>(
    skmd_cache: &'a [M3StaticSkmd],
    specs: &[BatchSpec],
) -> Vec<M3InstancedBatch<'a>> {
    let mut out = Vec::with_capacity(specs.len());
    for spec in specs {
        if let Some(skmd) = skmd_cache.get(spec.skmd_idx)
            && let Some(part) = skmd.parts.get(spec.part_idx)
        {
            out.push(M3InstancedBatch {
                part: &part.gpu,
                vertex_buffer: &part.vertex_buffer,
                vertex_offset: 0,
                instances: spec.start..spec.end,
            });
        }
    }
    out
}

impl BallisticMeshScene {
    fn ensure_visible_grid_overlays(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        options: &ViewportDisplayOptions,
    ) {
        if options.show_terrain_type && self.terrain_type_dirty {
            self.terrain_type_buf.upload(
                device,
                queue,
                &build_terrain_type_triangles(&self.mesh.mesh),
            );
            self.terrain_type_dirty = false;
            self.grid_overlay_upload_count += 1;
        }
        if options.show_render_grid && self.render_grid_dirty {
            self.render_grid_buf.upload(
                device,
                queue,
                &build_grid_wireframe_lines(&self.mesh.mesh, GridOverlayKind::Render),
            );
            self.render_grid_dirty = false;
            self.grid_overlay_upload_count += 1;
        }
        if options.show_physics_grid && self.physics_grid_dirty {
            self.physics_grid_buf.upload(
                device,
                queue,
                &build_grid_wireframe_lines(&self.mesh.mesh, GridOverlayKind::Physics),
            );
            self.physics_grid_dirty = false;
            self.grid_overlay_upload_count += 1;
        }
        if options.show_media_grid && self.media_grid_dirty {
            self.media_grid_buf.upload(
                device,
                queue,
                &build_grid_wireframe_lines(&self.mesh.mesh, GridOverlayKind::Media),
            );
            self.media_grid_dirty = false;
            self.grid_overlay_upload_count += 1;
        }
    }

    fn ensure_marker_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mode: MarkerDisplayMode,
    ) {
        if self.cached_marker_mode == Some(mode) {
            return;
        }
        let inputs: Vec<MarkerOverlayInput> = self
            .placed_markers
            .iter()
            .map(|m| {
                let has_m2_sprite = self.m2_target_mode
                    && m.marker_type == MarkerPaletteEntry::TYPE_UNIT
                    && self
                        .m2_unit_billboards
                        .as_ref()
                        .is_some_and(|b| b.instance_count > 0);
                let has_model = match mode {
                    MarkerDisplayMode::SimpleModels => {
                        has_m2_sprite || (m.skmd_idx.is_some() && !m.is_helper_model)
                    }
                    MarkerDisplayMode::ComplexModels => has_m2_sprite || m.skmd_idx.is_some(),
                    _ => false,
                };
                MarkerOverlayInput {
                    marker_type: m.marker_type,
                    difficulty_flags: m.difficulty_flags,
                    invisible: m.invisible,
                    world_pos: m.world_pos,
                    model_matrix: m.model_matrix,
                    local_bounds: m.local_bounds,
                    has_model,
                }
            })
            .collect();
        let verts = build_marker_overlay_lines(&inputs, mode);
        self.marker_overlay_buf.upload(device, queue, &verts);
        self.cached_marker_mode = Some(mode);
    }

    fn update_nearest_local_lights(&self, queue: &wgpu::Queue, cam_target: [f32; 3]) {
        if self.local_lights.is_empty() {
            return;
        }
        let mut ranked: Vec<(f32, PointLight)> = self
            .local_lights
            .iter()
            .map(|pl| {
                let dx = pl.pos[0] - cam_target[0];
                let dz = pl.pos[2] - cam_target[2];
                let score = (dx * dx + dz * dz).sqrt() - pl.pos[3];
                (score, *pl)
            })
            .collect();
        ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
        let top: Vec<PointLight> = ranked
            .into_iter()
            .take(mandrake_m3_render::model::M3_MAX_LOCAL_LIGHTS)
            .map(|(_, pl)| pl)
            .collect();
        self.detail_renderer.update_local_lights(queue, &top);
        self.untextured_detail_renderer
            .update_local_lights(queue, &top);
        self.model_renderer.update_local_lights(queue, &top);
    }

    fn ensure_model_instances(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mode: MarkerDisplayMode,
    ) {
        let key = (self.marker_revision, mode, self.m2_target_mode);
        if self.cached_instance_key == Some(key) {
            return;
        }
        self.opaque_specs.clear();
        self.translucent_specs.clear();

        let mut opaque_entries = Vec::new();
        let mut translucent_entries = Vec::new();
        if mode.shows_models() {
            let show_complex = mode.shows_complex_attachments();
            let hide_m3_unit_models = self.m2_target_mode && self.m2_unit_billboards.is_some();
            for marker in &self.placed_markers {
                if hide_m3_unit_models && marker.marker_type == MarkerPaletteEntry::TYPE_UNIT {
                    continue;
                }
                let Some(skmd_idx) = marker.skmd_idx else {
                    continue;
                };
                if !show_complex && marker.is_helper_model {
                    continue;
                }
                let mut u = M3ModelUniforms::from_matrix(marker.model_matrix);
                if marker.invisible {
                    u.tint = [0.78, 0.86, 1.0, 0.55];
                    translucent_entries.push(ModelDrawEntry {
                        skmd_idx,
                        part_idx: marker.part_idx,
                        uniforms: u,
                    });
                } else {
                    opaque_entries.push(ModelDrawEntry {
                        skmd_idx,
                        part_idx: marker.part_idx,
                        uniforms: u,
                    });
                }
                if show_complex {
                    for att in &marker.attachments {
                        let mut cu = M3ModelUniforms::from_matrix(att.world_matrix);
                        if marker.invisible {
                            cu.tint = [0.78, 0.86, 1.0, 0.55];
                            translucent_entries.push(ModelDrawEntry {
                                skmd_idx: att.skmd_idx,
                                part_idx: att.part_idx,
                                uniforms: cu,
                            });
                        } else {
                            opaque_entries.push(ModelDrawEntry {
                                skmd_idx: att.skmd_idx,
                                part_idx: att.part_idx,
                                uniforms: cu,
                            });
                        }
                    }
                }
            }
        }

        let mut opaque_uniforms = Vec::with_capacity(opaque_entries.len());
        pack_batches(
            &mut opaque_entries,
            &mut opaque_uniforms,
            &mut self.opaque_specs,
        );
        self.opaque_instance_buffer
            .upload(device, queue, &opaque_uniforms);

        let mut translucent_uniforms = Vec::with_capacity(translucent_entries.len());
        pack_batches(
            &mut translucent_entries,
            &mut translucent_uniforms,
            &mut self.translucent_specs,
        );
        self.translucent_instance_buffer
            .upload(device, queue, &translucent_uniforms);

        self.cached_instance_key = Some(key);
        self.instance_upload_count += 1;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color_srgb: &wgpu::TextureView,
        color_unorm: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        size: (u32, u32),
        editor_camera: &EditorCamera,
        options: &ViewportDisplayOptions,
        time_sec: f32,
    ) {
        let (width, height) = (size.0.max(1), size.1.max(1));
        let aspect = width as f32 / height as f32;
        let camera = editor_camera.to_camera();

        let uniforms = SceneUniforms::from_camera(&camera, aspect)
            .with_viewport(width, height)
            .with_fog(&self.fog);
        self.terrain_renderer.update_uniforms(queue, &uniforms);

        if let Some(water) = self.water.as_mut() {
            water.update_time(queue, time_sec);
        }
        self.update_nearest_local_lights(queue, camera.target);
        self.ensure_marker_overlay(device, queue, options.marker_mode);
        self.ensure_visible_grid_overlays(device, queue, options);
        self.ensure_model_instances(device, queue, options.marker_mode);

        let opaque_batches = resolve_batches(&self.skmd_cache, &self.opaque_specs);
        let translucent_batches = resolve_batches(&self.skmd_cache, &self.translucent_specs);
        let terrain_vb = self
            .lowered_terrain_vb
            .as_ref()
            .unwrap_or(&self.terrain_mesh.vertex_buffer);

        let render_shadows =
            options.marker_mode == MarkerDisplayMode::ComplexModels && !opaque_batches.is_empty();
        if render_shadows {
            let shadow_extent = (camera.distance * 1.15).clamp(8.0, 40.0);
            let shadow_u =
                self.shadow_map
                    .compute_uniforms(&self.light, camera.target, shadow_extent);
            self.shadow_map.upload_uniforms(queue, &shadow_u);
            self.shadow_map.render_static_occluders(
                encoder,
                &self.terrain_mesh,
                terrain_vb,
                self.opaque_instance_buffer.buffer(),
                &[],
            );
            self.shadow_map.render_shadow_map(
                encoder,
                self.opaque_instance_buffer.buffer(),
                &opaque_batches,
            );
        }

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Ballistic 3D Main Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_srgb,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if options.show_colormap {
                let terrain_tex_bg = self
                    .landscape_tex
                    .as_ref()
                    .map(|t| &t.bind_group)
                    .unwrap_or(&self.untextured_tex.bind_group);
                self.detail_renderer.render_terrain(
                    &mut pass,
                    &self.terrain_renderer,
                    &self.terrain_mesh,
                    Some(terrain_tex_bg),
                    terrain_vb,
                );
            } else {
                self.untextured_detail_renderer.render_terrain(
                    &mut pass,
                    &self.terrain_renderer,
                    &self.terrain_mesh,
                    Some(&self.untextured_tex.bind_group),
                    terrain_vb,
                );
            }

            if render_shadows {
                self.shadow_map.draw_on_terrain(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.terrain_mesh,
                    terrain_vb,
                );
            }

            if !opaque_batches.is_empty() {
                self.model_renderer.draw_instanced(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    self.opaque_instance_buffer.buffer(),
                    &opaque_batches,
                );
            }
            if !translucent_batches.is_empty() {
                self.model_renderer.draw_instanced_translucent(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    self.translucent_instance_buffer.buffer(),
                    &translucent_batches,
                );
            }
        }

        let has_m2_sprites = self.m2_target_mode
            && options.marker_mode.shows_models()
            && self
                .m2_unit_billboards
                .as_ref()
                .is_some_and(|b| b.instance_count > 0);
        let has_overlays = options.show_water && self.water.is_some()
            || options.show_ground_sprites && self.grsp.is_some()
            || has_m2_sprites
            || options.show_terrain_type
            || options.show_render_grid
            || options.show_physics_grid
            || options.show_media_grid
            || !self.marker_overlay_buf.is_empty()
            || !self.editor_overlay_tris_buf.is_empty()
            || !self.editor_overlay_lines_buf.is_empty();

        if has_overlays {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Ballistic 3D Overlay Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_unorm,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if options.show_water
                && let Some(water) = &self.water
            {
                water.draw(&mut pass, &self.terrain_renderer.uniform_bind_group);
            }

            if options.show_ground_sprites
                && let Some(grsp) = &self.grsp
            {
                for (shard, range) in &grsp.shard_runs {
                    self.billboard_renderer.render_range(
                        &mut pass,
                        Some(&self.terrain_renderer.uniform_bind_group),
                        Some(grsp.atlas.shard_bind_group(*shard)),
                        &grsp.instance_buffer,
                        range.clone(),
                    );
                }
            }

            if has_m2_sprites
                && let Some(m2_sprites) = &self.m2_unit_billboards
                && let (Some(atlas), Some(buf)) = (&m2_sprites.atlas, &m2_sprites.instance_buffer)
            {
                for (shard, range) in &m2_sprites.shard_runs {
                    self.billboard_renderer.render_range(
                        &mut pass,
                        Some(&self.terrain_renderer.uniform_bind_group),
                        Some(atlas.shard_bind_group(*shard)),
                        buf,
                        range.clone(),
                    );
                }
            }

            if options.show_terrain_type {
                self.overlay_renderer.draw_triangles(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.terrain_type_buf,
                );
            }
            if options.show_render_grid {
                self.overlay_renderer.draw_lines(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.render_grid_buf,
                );
            }
            if options.show_physics_grid {
                self.overlay_renderer.draw_lines(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.physics_grid_buf,
                );
            }
            if options.show_media_grid {
                self.overlay_renderer.draw_lines(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.media_grid_buf,
                );
            }
            if !self.marker_overlay_buf.is_empty() {
                self.overlay_renderer.draw_lines(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.marker_overlay_buf,
                );
            }
            if !self.editor_overlay_tris_buf.is_empty() {
                self.overlay_renderer.draw_triangles(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.editor_overlay_tris_buf,
                );
            }
            if !self.editor_overlay_lines_buf.is_empty() {
                self.overlay_renderer.draw_lines(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.editor_overlay_lines_buf,
                );
            }
        }
    }
}
