use crate::map_load::build_terrain_mesh;
use mandrake_tag::{MeshConnectorList, MeshTag};
use std::collections::BTreeMap;
use std::sync::Arc;

use super::landscape::update_water_terrain;
use super::{CELL_SIZE, Myth2RenderRig};

pub(super) struct PendingLandscapeDetail {
    batch_id: u64,
    detail: Arc<mandrake_render::detail::LandscapeDetail>,
    textures: mandrake_render::detail::DetailTextures,
    remaining_layers: usize,
}

impl Myth2RenderRig {
    pub(crate) fn pump_streaming(
        &mut self,
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
        local_time: i32,
        camera_eye: [f32; 3],
    ) -> Option<Arc<mandrake_render::detail::LandscapeDetail>> {
        if self.streamer.is_idle() && !self.scenery_hd_dirty {
            return None;
        }
        let blocking = !self.streamer.is_enabled();
        self.run_streaming_step(mesh_tag, connectors, local_time, camera_eye, blocking)
    }

    pub(crate) fn drain_streaming_sync(
        &mut self,
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
        local_time: i32,
        camera_eye: [f32; 3],
    ) -> Option<Arc<mandrake_render::detail::LandscapeDetail>> {
        if self.streamer.is_idle() && !self.scenery_hd_dirty {
            return None;
        }
        self.run_streaming_step(mesh_tag, connectors, local_time, camera_eye, true)
    }

    fn run_streaming_step(
        &mut self,
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
        local_time: i32,
        camera_eye: [f32; 3],
        blocking: bool,
    ) -> Option<Arc<mandrake_render::detail::LandscapeDetail>> {
        use crate::asset_stream::{StreamUploadOutcome, StreamUploadPayload};

        let mut finished_detail: Option<(
            mandrake_render::detail::DetailTextures,
            Arc<mandrake_render::detail::LandscapeDetail>,
        )> = None;
        let mut upgraded: BTreeMap<usize, [f32; 2]> = BTreeMap::new();
        let mut scenery_dirty = false;
        let mut team_cache_rebuilt = false;

        let streamer = &mut self.streamer;
        let sprite_mgr = &mut self.sprite_mgr;
        let terrain_renderer = &mut self.terrain_renderer;
        let pending_detail = &mut self.pending_detail;
        let device = &self.device;
        let queue = &self.queue;
        let atlas_layout = &self.billboard_renderer.texture_bind_group_layout;

        let mut handle_payload = |payload: StreamUploadPayload| -> StreamUploadOutcome {
            match payload {
                StreamUploadPayload::LandscapeDetailStart(start) => {
                    let layout = terrain_renderer.detail_bind_group_layout(device).clone();
                    let textures = mandrake_render::detail::DetailTextures::allocate_empty(
                        device,
                        &layout,
                        start.width,
                        start.height,
                        start.layers,
                        start.mips,
                    );
                    if start.total_to_upload == 0 {
                        finished_detail = Some((textures, start.detail));
                        *pending_detail = None;
                    } else {
                        *pending_detail = Some(PendingLandscapeDetail {
                            batch_id: start.batch_id,
                            detail: start.detail,
                            textures,
                            remaining_layers: start.total_to_upload,
                        });
                    }
                    StreamUploadOutcome::NONE
                }
                StreamUploadPayload::LandscapeDetailLayer(layer) => {
                    let mut uploaded = 0usize;
                    let mut completed = false;
                    if let Some(pending) = pending_detail.as_mut()
                        && pending.batch_id == layer.batch_id
                    {
                        uploaded = pending.textures.upload_layer(
                            queue,
                            layer.layer_index,
                            &layer.mip_chain,
                        );
                        pending.remaining_layers = pending.remaining_layers.saturating_sub(1);
                        if pending.remaining_layers == 0 {
                            completed = true;
                        }
                    }
                    if completed && let Some(done) = pending_detail.take() {
                        finished_detail = Some((done.textures, done.detail));
                    }
                    StreamUploadOutcome::detail_layer(uploaded)
                }
                StreamUploadPayload::HdCollectionBound { coll_id, bound } => {
                    let (rebuilt, bytes) = sprite_mgr.attach_hd_detail_collection(
                        coll_id,
                        bound,
                        device,
                        queue,
                        atlas_layout,
                    );
                    team_cache_rebuilt |= rebuilt;
                    StreamUploadOutcome::hd_upgrade(bytes)
                }
                StreamUploadPayload::HdAtlasCells(cells) => {
                    let bytes = sprite_mgr.atlas.replace_frames_from_cell(
                        device,
                        queue,
                        atlas_layout,
                        &cells.cell,
                        &cells.targets,
                    );
                    if bytes > 0 {
                        scenery_dirty |= cells.is_scenery;
                        let entry = upgraded.entry(cells.base_atlas_idx).or_insert([1.0, 1.0]);
                        if let Some(r) = cells.world_size_ratio {
                            *entry = r;
                        }
                    }
                    StreamUploadOutcome::hd_upgrade(bytes)
                }
                StreamUploadPayload::M3DetailStart(_)
                | StreamUploadPayload::M3DetailLayer { .. }
                | StreamUploadPayload::M3TxstReady { .. } => StreamUploadOutcome::NONE,
            }
        };

        if blocking || !streamer.is_enabled() {
            streamer.drain_all_blocking(&mut handle_payload);
        } else {
            streamer.pump_uploads(&mut handle_payload);
        }

        if !upgraded.is_empty() {
            self.sprite_mgr.apply_hd_atlas_batch(&upgraded);
            self.dynamic_scenery_cache.billboard_key = None;
            self.dynamic_scenery_cache.shadow_key = None;
        }
        if team_cache_rebuilt || !upgraded.is_empty() {
            self.frame_caches.invalidate_sprites();
        }
        self.scenery_hd_dirty |= scenery_dirty;
        if should_rebuild_static_scenery(
            self.scenery_hd_dirty,
            blocking,
            self.streamer.is_enabled(),
            self.streamer.has_pending_scenery_hd(),
        ) {
            self.scenery_hd_dirty = false;
            self.static_scenery_cache.rebuild_billboards_for_hd_upgrade(
                mesh_tag,
                connectors,
                &self.sprite_mgr,
                &self.scenery_animator,
                local_time,
                camera_eye,
                self.fire.is_some(),
                self.frame_caches.media_revision,
                &mut self.scenery_billboards,
                &mut self.scenery_ripples,
            );
            self.scenery_ripples_time = Some(local_time);
            self.static_ripples_gen = self.static_ripples_gen.wrapping_add(1);
            self.on_static_scenery_rebuilt(mesh_tag);
        }

        if let Some((detail_textures, detail)) = finished_detail {
            self.terrain_renderer
                .attach_detail_textures(Some(detail_textures));
            self.terrain_mesh = build_terrain_mesh(
                &self.device,
                self.mesh_ripple.mesh(mesh_tag),
                CELL_SIZE,
                self.sprite_mgr.scenery_objects.media.as_deref(),
                Some(&detail),
                self.mesh_ripple.lod(),
            );
            self.media_time = None;
            if let Some(water) = self.water.as_mut() {
                update_water_terrain(
                    water,
                    &self.device,
                    &self.queue,
                    self.mesh_ripple.mesh(mesh_tag),
                    &mut self.terrain_mesh,
                );
            }
            return Some(detail);
        }
        None
    }
}

pub(super) fn should_rebuild_static_scenery(
    scenery_hd_dirty: bool,
    blocking: bool,
    streamer_enabled: bool,
    has_pending_scenery_hd: bool,
) -> bool {
    scenery_hd_dirty && (blocking || !streamer_enabled || !has_pending_scenery_hd)
}
