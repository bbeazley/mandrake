use std::collections::hash_map::Entry;

use mandrake_common::FourCC;
use mandrake_m3_render::M3ModelUniforms;
use mandrake_m3_sim::{M3ScenerySnapshot, M3SimSnapshot};
use mandrake_view::m3::tree_sway::TreeSwayInstance;
use mandrake_view::m3::{m3_model_matrix_angles, skan_animation_frame_count};

use super::super::super::effects::{DynamicBoneEffect, DynamicEffectOwner};
use super::super::super::map::M3Map;
use super::super::super::skmd::{
    interpolate_skan_pose, m3_fixed_to_world, skan_anim_clamps, transform_point,
};
use super::super::*;
use super::CollectVisibleModelsCtx;

impl M3GpuScene {
    fn build_scenery_transform_cache_entry(
        &mut self,
        scenery_idx: usize,
        s: &M3ScenerySnapshot,
        skmd_id: FourCC,
        skmd_idx: usize,
        world_pos: [f32; 3],
        animated_or_attached: bool,
    ) -> Option<CachedSceneryTransform> {
        let part_idx =
            self.skmd_cache[skmd_idx].pick_part_index(s.skmd_part as i16, s.object_index);
        let (alpha_tested, has_static_att, has_lpgr_attachments) =
            self.skmd_cache[skmd_idx].parts.get(part_idx).map(|p| {
                (
                    p.gpu.alpha_tested,
                    !p.skmd_attachments.is_empty(),
                    !p.lpgr_attachments.is_empty(),
                )
            })?;
        let scale = if s.scale > 0 {
            f32::from(s.scale) / 256.0
        } else {
            1.0
        };
        let matrix = m3_model_matrix_angles(world_pos, s.facing, s.pitch, s.roll, scale);
        let model_u = M3ModelUniforms::from_matrix(matrix);
        let bounds = self.ensure_part_bounds(skmd_idx, part_idx);
        let bound_center = transform_point_mat4(&matrix, bounds.center);
        let bound_radius = if s.sway || s.anim_index.is_some() {
            bounds.mesh_radius * scale * 1.40 + 1.0
        } else if has_static_att || !s.attached_skmds.is_empty() {
            bounds.mesh_radius * scale * 1.25 + 1.5
        } else {
            bounds.mesh_radius * scale * 1.05 + 0.5
        };
        let cached = CachedSceneryTransform {
            object_index: s.object_index,
            x: s.x,
            y: s.y,
            z: s.z,
            facing: s.facing,
            pitch: s.pitch,
            roll: s.roll,
            scale: s.scale,
            skmd_tag: skmd_id,
            skmd_part: s.skmd_part as i16,
            sway: s.sway,
            animated_or_attached,
            skmd_idx,
            part_idx,
            alpha_tested,
            has_lpgr_attachments,
            world_pos,
            bound_center,
            bound_radius,
            uniforms: model_u,
        };
        self.scenery_transform_cache[scenery_idx] = Some(cached);
        Some(cached)
    }

    pub(in super::super) fn sync_scenery_spatial_index(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &M3Map,
        snap: &M3SimSnapshot,
    ) {
        if let Some(prev) = self.scenery_spatial.source_arc.as_ref() {
            if std::sync::Arc::ptr_eq(prev, &snap.scenery) {
                return;
            }
            if prev.len() == snap.scenery.len()
                && prev.iter().zip(snap.scenery.iter()).all(|(a, b)| {
                    let a_dyn = a.sway || (a.animating && a.anim_index.is_some());
                    let b_dyn = b.sway || (b.animating && b.anim_index.is_some());
                    if a_dyn && b_dyn {
                        a.alive == b.alive
                            && a.object_index == b.object_index
                            && a.x == b.x
                            && a.y == b.y
                            && a.z == b.z
                            && a.facing == b.facing
                            && a.pitch == b.pitch
                            && a.roll == b.roll
                            && a.scale == b.scale
                            && a.skmd_tag == b.skmd_tag
                            && a.skmd_part == b.skmd_part
                            && a.sway == b.sway
                            && a.attached_skmds.is_empty() == b.attached_skmds.is_empty()
                    } else {
                        a == b
                    }
                })
            {
                self.scenery_spatial.source_arc = Some(std::sync::Arc::clone(&snap.scenery));
                return;
            }
        }

        if self.scenery_transform_cache.len() != snap.scenery.len() {
            self.scenery_transform_cache
                .resize(snap.scenery.len(), None);
        }
        let mut build_static = std::mem::take(&mut self.scenery_spatial.scratch_build_static);
        let mut build_dynamic = std::mem::take(&mut self.scenery_spatial.scratch_build_dynamic);
        let mut sway_indices = std::mem::take(&mut self.scenery_spatial.sway_indices);
        build_static.clear();
        build_dynamic.clear();
        sway_indices.clear();
        let mut has_held_anim_scenery = false;

        for (scenery_idx, s) in snap.scenery.iter().enumerate() {
            if !s.alive {
                self.tree_sway.remove(&s.object_index);
                self.scenery_transform_cache[scenery_idx] = None;
                continue;
            }
            let Some(skmd_id) = s.skmd_tag else {
                self.scenery_transform_cache[scenery_idx] = None;
                continue;
            };
            let is_dynamic_scenery = s.sway || (s.animating && s.anim_index.is_some());
            if s.sway {
                sway_indices.push(scenery_idx as u32);
            }
            if !is_dynamic_scenery && s.anim_index.is_some() {
                has_held_anim_scenery = true;
            }
            let animated_or_attached = s.anim_index.is_some() || !s.attached_skmds.is_empty();
            let cached_xform = self.scenery_transform_cache[scenery_idx].filter(|c| {
                c.object_index == s.object_index
                    && c.x == s.x
                    && c.y == s.y
                    && c.z == s.z
                    && c.facing == s.facing
                    && c.pitch == s.pitch
                    && c.roll == s.roll
                    && c.scale == s.scale
                    && c.skmd_tag == skmd_id
                    && c.skmd_part == s.skmd_part as i16
                    && c.sway == s.sway
                    && c.animated_or_attached == animated_or_attached
            });
            let spatial_item = if let Some(c) = cached_xform {
                ScenerySpatialItem {
                    index: scenery_idx as u32,
                    world_pos: c.world_pos,
                    bound_center: c.bound_center,
                    bound_radius: c.bound_radius,
                    has_lpgr: c.has_lpgr_attachments,
                }
            } else {
                let world_pos = m3_fixed_to_world(&map.mesh.mesh, s.x, s.y, s.z);
                let Some(skmd_idx) =
                    self.ensure_skmd(&map.archive, skmd_id, "", None, None, device, queue)
                else {
                    self.scenery_transform_cache[scenery_idx] = None;
                    continue;
                };
                if self.skmd_cache[skmd_idx].parts.is_empty() {
                    self.scenery_transform_cache[scenery_idx] = None;
                    if self.skmd_cache[skmd_idx].attachments.is_empty() {
                        continue;
                    }
                    ScenerySpatialItem {
                        index: scenery_idx as u32,
                        world_pos,
                        bound_center: world_pos,
                        bound_radius: 0.0,
                        has_lpgr: true,
                    }
                } else {
                    let Some(c) = self.build_scenery_transform_cache_entry(
                        scenery_idx,
                        s,
                        skmd_id,
                        skmd_idx,
                        world_pos,
                        animated_or_attached,
                    ) else {
                        self.scenery_transform_cache[scenery_idx] = None;
                        continue;
                    };
                    ScenerySpatialItem {
                        index: scenery_idx as u32,
                        world_pos: c.world_pos,
                        bound_center: c.bound_center,
                        bound_radius: c.bound_radius,
                        has_lpgr: c.has_lpgr_attachments,
                    }
                }
            };
            if is_dynamic_scenery {
                build_dynamic.push(spatial_item);
            } else {
                build_static.push(spatial_item);
            }
        }

        self.scenery_spatial.static_grid.build(&build_static);
        self.scenery_spatial.dynamic_grid.build(&build_dynamic);
        self.scenery_spatial.scratch_build_static = build_static;
        self.scenery_spatial.scratch_build_dynamic = build_dynamic;
        self.scenery_spatial.sway_indices = sway_indices;
        self.scenery_spatial.has_held_anim_scenery = has_held_anim_scenery;
        self.scenery_spatial.static_epoch = self.scenery_spatial.static_epoch.wrapping_add(1);
        self.scenery_spatial.source_arc = Some(std::sync::Arc::clone(&snap.scenery));
    }

    pub(super) fn collect_scenery_models(
        &mut self,
        ctx: &mut CollectVisibleModelsCtx<'_, '_>,
        snap: &M3SimSnapshot,
        interp_prev: Option<&M3SimSnapshot>,
        new_sway_tick: bool,
    ) -> bool {
        if new_sway_tick && !self.scratch_sway_waves.is_empty() && !self.tree_sway.is_empty() {
            for &scenery_idx_u32 in &self.scenery_spatial.sway_indices {
                let s = &snap.scenery[scenery_idx_u32 as usize];
                if let Some(entry) = self.tree_sway.get_mut(&s.object_index) {
                    for wave in &self.scratch_sway_waves {
                        if let Some(speed) =
                            wave.knockback_for_tree(s.x, s.y, s.z, s.col_radius, s.min_z, s.max_z)
                        {
                            entry.instance.apply_explosion_impulse(
                                [s.x, s.y, s.z],
                                s.min_z,
                                s.max_z,
                                wave.origin,
                                speed,
                            );
                        }
                    }
                }
            }
        }

        let mut query_indices = std::mem::take(&mut self.scenery_spatial.scratch_query_indices);
        let mut static_uses_sim_tick = false;
        let mut entry_lpgrs: Vec<DynamicBoneEffect> = Vec::new();

        if !ctx.static_cache_hit {
            let mut cached_static_lpgrs = std::mem::take(&mut self.cached_static_scenery_lpgrs);
            cached_static_lpgrs.clear();
            self.scenery_spatial.static_grid.query_into(
                ctx.cam_target,
                ctx.cull_radius_sq,
                ctx.camera_frustum,
                ctx.shadow_frustum,
                &mut query_indices,
            );
            for &idx_u32 in &query_indices {
                entry_lpgrs.clear();
                static_uses_sim_tick |= self.collect_scenery_entry(
                    ctx,
                    snap,
                    interp_prev,
                    new_sway_tick,
                    idx_u32 as usize,
                    &mut entry_lpgrs,
                );
                for effect in entry_lpgrs.drain(..) {
                    cached_static_lpgrs.push(OrderedStaticLpgr {
                        scenery_idx: idx_u32,
                        effect,
                    });
                }
            }
            self.cached_static_scenery_lpgrs = cached_static_lpgrs;
        }

        let mut dyn_lpgrs = std::mem::take(&mut self.scratch_dynamic_scenery_lpgrs);
        dyn_lpgrs.clear();
        self.scenery_spatial.dynamic_grid.query_into(
            ctx.cam_target,
            ctx.cull_radius_sq,
            ctx.camera_frustum,
            ctx.shadow_frustum,
            &mut query_indices,
        );
        for &idx_u32 in &query_indices {
            entry_lpgrs.clear();
            self.collect_scenery_entry(
                ctx,
                snap,
                interp_prev,
                new_sway_tick,
                idx_u32 as usize,
                &mut entry_lpgrs,
            );
            for effect in entry_lpgrs.drain(..) {
                dyn_lpgrs.push(OrderedStaticLpgr {
                    scenery_idx: idx_u32,
                    effect,
                });
            }
        }

        if dyn_lpgrs.is_empty() {
            ctx.dynamic_lpgrs
                .extend(self.cached_static_scenery_lpgrs.iter().map(|e| e.effect));
        } else if self.cached_static_scenery_lpgrs.is_empty() {
            ctx.dynamic_lpgrs.extend(dyn_lpgrs.iter().map(|e| e.effect));
        } else {
            let mut si = 0usize;
            let mut di = 0usize;
            while si < self.cached_static_scenery_lpgrs.len() && di < dyn_lpgrs.len() {
                if self.cached_static_scenery_lpgrs[si].scenery_idx <= dyn_lpgrs[di].scenery_idx {
                    ctx.dynamic_lpgrs
                        .push(self.cached_static_scenery_lpgrs[si].effect);
                    si += 1;
                } else {
                    ctx.dynamic_lpgrs.push(dyn_lpgrs[di].effect);
                    di += 1;
                }
            }
            ctx.dynamic_lpgrs.extend(
                self.cached_static_scenery_lpgrs[si..]
                    .iter()
                    .map(|e| e.effect),
            );
            ctx.dynamic_lpgrs
                .extend(dyn_lpgrs[di..].iter().map(|e| e.effect));
        }
        self.scratch_dynamic_scenery_lpgrs = dyn_lpgrs;
        self.scenery_spatial.scratch_query_indices = query_indices;
        static_uses_sim_tick
    }

    fn collect_scenery_entry(
        &mut self,
        ctx: &mut CollectVisibleModelsCtx<'_, '_>,
        snap: &M3SimSnapshot,
        interp_prev: Option<&M3SimSnapshot>,
        new_sway_tick: bool,
        scenery_idx: usize,
        dynamic_lpgrs: &mut Vec<DynamicBoneEffect>,
    ) -> bool {
        let device = ctx.device;
        let queue = ctx.queue;
        let map = ctx.map;
        let alpha = ctx.alpha;
        let cam_target = ctx.cam_target;
        let cull_radius_sq = ctx.cull_radius_sq;
        let camera_frustum = ctx.camera_frustum;
        let shadow_frustum = ctx.shadow_frustum;
        let sim_tick = ctx.sim_tick;
        let frame_id = ctx.frame_id;
        let visible_scenery: &mut Vec<VisibleModelEntry> = ctx.visible_scenery;
        let shadow_static: &mut Vec<VisibleModelEntry> = ctx.shadow_static;
        let visible_dynamic: &mut Vec<VisibleModelEntry> = ctx.visible_dynamic;
        let shadow_dynamic: &mut Vec<VisibleModelEntry> = ctx.shadow_dynamic;

        let s = &snap.scenery[scenery_idx];
        let Some(skmd_id) = s.skmd_tag else {
            return false;
        };
        let animated_or_attached = s.anim_index.is_some() || !s.attached_skmds.is_empty();
        let cached_xform = self.scenery_transform_cache[scenery_idx].filter(|c| {
            c.object_index == s.object_index
                && c.x == s.x
                && c.y == s.y
                && c.z == s.z
                && c.facing == s.facing
                && c.pitch == s.pitch
                && c.roll == s.roll
                && c.scale == s.scale
                && c.skmd_tag == skmd_id
                && c.skmd_part == s.skmd_part as i16
                && c.sway == s.sway
                && c.animated_or_attached == animated_or_attached
        });
        let cached = if let Some(c) = cached_xform {
            let dx = c.world_pos[0] - cam_target[0];
            let dz = c.world_pos[2] - cam_target[2];
            if dx * dx + dz * dz > cull_radius_sq {
                return false;
            }
            c
        } else {
            let world_pos = m3_fixed_to_world(&map.mesh.mesh, s.x, s.y, s.z);
            let dx = world_pos[0] - cam_target[0];
            let dz = world_pos[2] - cam_target[2];
            if dx * dx + dz * dz > cull_radius_sq {
                return false;
            }
            let Some(skmd_idx) =
                self.ensure_skmd(&map.archive, skmd_id, "", None, None, device, queue)
            else {
                return false;
            };
            if self.skmd_cache[skmd_idx].parts.is_empty() {
                self.scenery_transform_cache[scenery_idx] = None;
                if !self.skmd_cache[skmd_idx].attachments.is_empty() {
                    let scale = if s.scale > 0 {
                        f32::from(s.scale) / 256.0
                    } else {
                        1.0
                    };
                    let matrix =
                        m3_model_matrix_angles(world_pos, s.facing, s.pitch, s.roll, scale);
                    for (att_i, att) in self.skmd_cache[skmd_idx].attachments.iter().enumerate() {
                        let pos = transform_point(&matrix, att.local_pos);
                        let phase = (s.object_index as f32) * 1.73 + (att_i as f32) * 0.61;
                        dynamic_lpgrs.push(DynamicBoneEffect {
                            owner: DynamicEffectOwner::Scenery(s.object_index),
                            slot: att_i,
                            render_world_pos: pos,
                            sim_world_pos: pos,
                            spawn_prev_world_pos: None,
                            world_vel: None,
                            tag: att.tag,
                            phase,
                            owner_color: None,
                        });
                    }
                }
                return false;
            }
            let Some(c) = self.build_scenery_transform_cache_entry(
                scenery_idx,
                s,
                skmd_id,
                skmd_idx,
                world_pos,
                animated_or_attached,
            ) else {
                return false;
            };
            c
        };

        let in_camera = camera_frustum.intersects_sphere(cached.bound_center, cached.bound_radius);
        let in_shadow = shadow_frustum.intersects_sphere(cached.bound_center, cached.bound_radius);
        if !in_camera && !in_shadow && !cached.has_lpgr_attachments {
            return false;
        }
        let skmd_idx = cached.skmd_idx;
        let part_idx = cached.part_idx;
        let alpha_tested = cached.alpha_tested;
        let has_lpgr_attachments = cached.has_lpgr_attachments;
        let model_u = cached.uniforms;
        let matrix = model_u.model_matrix;

        if !in_camera && !in_shadow {
            if has_lpgr_attachments {
                let clamp = s.anim_clamped
                    || s.anim_index.is_some_and(|a| {
                        skan_anim_clamps(self.skmd_cache[skmd_idx].skan.as_deref(), a)
                    });
                let pose_ref = PoseBufferRef::Cached(self.ensure_cached_pose(
                    device,
                    skmd_idx,
                    part_idx,
                    s.anim_index.map(usize::from),
                    f32::from(s.frame_index) + s.frame_frac,
                    clamp,
                    frame_id,
                ));
                self.collect_part_lpgrs(
                    DynamicEffectOwner::Scenery(s.object_index),
                    0,
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    matrix,
                    matrix,
                    None,
                    s.object_index,
                    None,
                    dynamic_lpgrs,
                );
            }
            return false;
        }

        let pose_ref = if s.sway
            && let Some(part) = self.skmd_cache[skmd_idx].parts.get(part_idx)
            && let Some(sway_mesh) = part.sway_mesh.as_ref()
        {
            let need_attachments = !s.attached_skmds.is_empty()
                || !part.skmd_attachments.is_empty()
                || !part.lpgr_attachments.is_empty();
            let mut was_new = false;
            let entry = match self.tree_sway.entry(s.object_index) {
                Entry::Occupied(mut occ) => {
                    let e = occ.get();
                    if e.skmd_idx != skmd_idx
                        || e.part_idx != part_idx
                        || e.x != s.x
                        || e.y != s.y
                        || e.z != s.z
                        || e.facing != s.facing
                    {
                        was_new = true;
                        occ.insert(CachedTreeSway {
                            skmd_idx,
                            part_idx,
                            x: s.x,
                            y: s.y,
                            z: s.z,
                            facing: s.facing,
                            instance: TreeSwayInstance::new(sway_mesh, s.x, s.y, s.z, s.facing),
                            cached_verts: Vec::new(),
                            cached_bones: Vec::new(),
                            cached_tick: None,
                            cached_q_alpha: u8::MAX,
                            version: 0,
                        });
                    }
                    occ.into_mut()
                }
                Entry::Vacant(vac) => {
                    was_new = true;
                    vac.insert(CachedTreeSway {
                        skmd_idx,
                        part_idx,
                        x: s.x,
                        y: s.y,
                        z: s.z,
                        facing: s.facing,
                        instance: TreeSwayInstance::new(sway_mesh, s.x, s.y, s.z, s.facing),
                        cached_verts: Vec::new(),
                        cached_bones: Vec::new(),
                        cached_tick: None,
                        cached_q_alpha: u8::MAX,
                        version: 0,
                    })
                }
            };
            if was_new && new_sway_tick && !self.scratch_sway_waves.is_empty() {
                for wave in &self.scratch_sway_waves {
                    if let Some(speed) =
                        wave.knockback_for_tree(s.x, s.y, s.z, s.col_radius, s.min_z, s.max_z)
                    {
                        entry.instance.apply_explosion_impulse(
                            [s.x, s.y, s.z],
                            s.min_z,
                            s.max_z,
                            wave.origin,
                            speed,
                        );
                    }
                }
            }
            if entry.instance.last_stepped_tick() != Some(snap.tick) {
                entry
                    .instance
                    .step(sway_mesh, snap.tick, snap.wind_velocity);
            }
            let q_alpha_4 = if entry.instance.has_blast() {
                (alpha * 4.0).round() as u8
            } else if entry.instance.max_bone_delta() > TREE_SWAY_BONE_EPS {
                ((alpha * 2.0).round() as u8) * 2
            } else {
                4
            };
            if entry.cached_tick == Some(snap.tick)
                && entry.cached_q_alpha == q_alpha_4
                && !entry.cached_verts.is_empty()
            {
                self.tree_sway_cache_hits = self.tree_sway_cache_hits.wrapping_add(1);
                if need_attachments {
                    self.scratch_bones.clear();
                    self.scratch_bones.extend_from_slice(&entry.cached_bones);
                }
            } else {
                entry
                    .instance
                    .interpolated_bones(f32::from(q_alpha_4) * 0.25, &mut self.scratch_bones);
                let unchanged = !entry.cached_verts.is_empty()
                    && bones_within_eps(
                        &entry.cached_bones,
                        &self.scratch_bones,
                        TREE_SWAY_BONE_EPS,
                    );
                if unchanged {
                    self.tree_sway_cache_hits = self.tree_sway_cache_hits.wrapping_add(1);
                } else {
                    self.tree_sway_cache_misses = self.tree_sway_cache_misses.wrapping_add(1);
                    sway_mesh.skin_with_bones(
                        &self.scratch_bones,
                        &mut entry.cached_verts,
                        &mut self.scratch_qv,
                    );
                    entry.cached_bones.clear();
                    entry.cached_bones.extend_from_slice(&self.scratch_bones);
                    self.next_arena_version = self.next_arena_version.wrapping_add(1);
                    entry.version = self.next_arena_version;
                }
                entry.cached_tick = Some(snap.tick);
                entry.cached_q_alpha = q_alpha_4;
            }
            let byte_offset = self
                .dynamic_vertex_buffer
                .push_vertices(&entry.cached_verts);
            self.scratch_arena_manifest
                .push(DynamicArenaEntryId::SwayTree {
                    object_index: s.object_index,
                    version: entry.version,
                });
            PoseBufferRef::DynamicArena(byte_offset)
        } else if let Some(cur_anim) = s.anim_index {
            let prev_s = interp_prev.and_then(|ps| {
                ps.scenery
                    .get(scenery_idx)
                    .filter(|prev| prev.object_index == s.object_index)
                    .or_else(|| {
                        ps.scenery
                            .binary_search_by_key(&s.object_index, |prev| prev.object_index)
                            .ok()
                            .map(|i| &ps.scenery[i])
                    })
            });
            let skan = self.skmd_cache[skmd_idx].skan.as_deref();
            let frame_count = skan.map_or(1, |sk| {
                skan_animation_frame_count(sk, usize::from(cur_anim))
            });
            let clamp = s.anim_clamped || skan_anim_clamps(skan, cur_anim);
            let pose = interpolate_skan_pose(
                prev_s.and_then(|ps| ps.anim_index),
                prev_s.map_or(s.frame_index, |ps| ps.frame_index),
                prev_s.map_or(s.frame_frac, |ps| ps.frame_frac),
                prev_s.and_then(|ps| ps.prev_anim),
                prev_s.map_or(s.blend_weight, |ps| ps.blend_weight),
                cur_anim,
                s.frame_index,
                s.frame_frac,
                s.prev_anim,
                s.prev_frame,
                s.blend_weight,
                clamp,
                frame_count,
                alpha,
            );
            self.skin_or_cache_pose(device, skmd_idx, part_idx, pose, frame_id)
        } else {
            // Original engine renders bind pose when a skeletal model has no active or held animation.
            PoseBufferRef::Cached(
                self.ensure_cached_pose(device, skmd_idx, part_idx, None, 0.0, false, frame_id),
            )
        };
        let entry = VisibleModelEntry {
            skmd_idx,
            part_idx,
            pose_ref,
            alpha_tested,
            uniforms: model_u,
            shadow_anchor: None,
        };
        let is_dynamic_scenery = s.sway || (s.animating && s.anim_index.is_some());
        let (att_main, att_shadow) = if is_dynamic_scenery {
            if in_camera {
                visible_dynamic.push(entry);
            }
            if in_shadow {
                shadow_dynamic.push(entry);
            }
            (
                in_camera.then_some(&mut *visible_dynamic),
                in_shadow.then_some(&mut *shadow_dynamic),
            )
        } else {
            if in_camera {
                visible_scenery.push(entry);
            }
            if in_shadow {
                shadow_static.push(entry);
            }
            (
                in_camera.then_some(&mut *visible_scenery),
                in_shadow.then_some(&mut *shadow_static),
            )
        };

        if has_lpgr_attachments {
            self.collect_part_lpgrs(
                DynamicEffectOwner::Scenery(s.object_index),
                0,
                skmd_idx,
                part_idx,
                pose_ref,
                matrix,
                matrix,
                None,
                s.object_index,
                None,
                dynamic_lpgrs,
            );
        }

        self.emit_attached_skmds(
            device,
            queue,
            &map.archive,
            DynamicEffectOwner::Scenery(s.object_index),
            skmd_idx,
            part_idx,
            pose_ref,
            matrix,
            matrix,
            matrix,
            None,
            None,
            None,
            &s.attached_skmd_parts,
            Some(&s.attached_skmds),
            s.object_index,
            sim_tick,
            0,
            att_main,
            att_shadow,
            None,
            dynamic_lpgrs,
        )
    }
}
