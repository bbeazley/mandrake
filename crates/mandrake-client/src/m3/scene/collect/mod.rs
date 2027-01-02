use mandrake_m3_render::M3ModelUniforms;
use mandrake_m3_sim::M3SimSnapshot;
use mandrake_view::m3::tree_sway::ExplosionWaveInput;

use super::super::effects::{DynamicBoneEffect, DynamicEffectOwner};
use super::super::map::M3Map;
use super::super::ragdoll::{M3RagdollManager, PendingVisualLpgr};
use super::super::skmd::BoneEffectTag;
use super::*;

mod monsters;
mod projectiles;
mod scenery;

pub(super) struct CollectVisibleModelsCtx<'a, 'r> {
    pub(super) device: &'a wgpu::Device,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) map: &'a M3Map,
    pub(super) snapshot: Option<&'a M3SimSnapshot>,
    pub(super) prev_snapshot: Option<&'a M3SimSnapshot>,
    pub(super) alpha: f32,
    pub(super) cam_target: [f32; 3],
    pub(super) cull_radius_sq: f32,
    pub(super) camera_frustum: &'a Frustum,
    pub(super) shadow_frustum: &'a Frustum,
    pub(super) sim_tick: u32,
    pub(super) frame_id: u64,
    pub(super) local_team: i16,
    pub(super) rewound: bool,
    pub(super) static_cache_hit: bool,
    pub(super) ragdolls: Option<&'r mut M3RagdollManager>,
    pub(super) visible_scenery: &'a mut Vec<VisibleModelEntry>,
    pub(super) shadow_static: &'a mut Vec<VisibleModelEntry>,
    pub(super) visible_dynamic: &'a mut Vec<VisibleModelEntry>,
    pub(super) shadow_dynamic: &'a mut Vec<VisibleModelEntry>,
    pub(super) visible_translucent: &'a mut Vec<VisibleModelEntry>,
    pub(super) dynamic_lpgrs: &'a mut Vec<DynamicBoneEffect>,
    pub(super) pending_visual_lpgrs: &'a mut Vec<PendingVisualLpgr>,
}

impl M3GpuScene {
    pub(super) fn collect_visible_models(
        &mut self,
        ctx: &mut CollectVisibleModelsCtx<'_, '_>,
    ) -> bool {
        self.dynamic_vertex_buffer.clear();
        self.frame_blended_slices.clear();
        self.scratch_arena_manifest.clear();
        if ctx.rewound {
            self.blended_pose_cache.clear();
            self.uploaded_arena_manifest.clear();
        }

        let mut static_uses_sim_tick = false;
        if ctx.static_cache_hit {
            ctx.dynamic_lpgrs
                .extend_from_slice(&self.cached_placed_lpgrs);
        } else {
            self.cached_placed_lpgrs.clear();
            let lpgr_start = ctx.dynamic_lpgrs.len();
            static_uses_sim_tick |= self.collect_placed_models(ctx);
            self.cached_placed_lpgrs
                .extend_from_slice(&ctx.dynamic_lpgrs[lpgr_start..]);
        }

        if ctx.rewound {
            self.prev_proj_lookup_key = None;
            self.proj_transform_cache.clear();
        }

        if let Some(snap) = ctx.snapshot {
            let interp_prev = if ctx.alpha < 0.9999 {
                ctx.prev_snapshot
            } else {
                None
            };
            let new_sway_tick = self.prepare_snapshot_collect_state(ctx, snap, interp_prev);
            static_uses_sim_tick |=
                self.collect_scenery_models(ctx, snap, interp_prev, new_sway_tick);
            self.collect_monster_models(ctx, snap, interp_prev);
            self.collect_projectile_models(ctx, snap, interp_prev);
            self.collect_ragdoll_visual_props(ctx);
        }
        static_uses_sim_tick
    }

    fn collect_placed_models(&mut self, ctx: &mut CollectVisibleModelsCtx<'_, '_>) -> bool {
        if self.placed_models.is_empty() {
            return false;
        }
        let device = ctx.device;
        let queue = ctx.queue;
        let map = ctx.map;
        let cam_target = ctx.cam_target;
        let cull_radius_sq = ctx.cull_radius_sq;
        let camera_frustum = ctx.camera_frustum;
        let shadow_frustum = ctx.shadow_frustum;
        let sim_tick = ctx.sim_tick;
        let frame_id = ctx.frame_id;
        let visible_scenery: &mut Vec<VisibleModelEntry> = ctx.visible_scenery;
        let shadow_static: &mut Vec<VisibleModelEntry> = ctx.shadow_static;
        let dynamic_lpgrs: &mut Vec<DynamicBoneEffect> = ctx.dynamic_lpgrs;

        let mut uses_sim_tick = false;
        let mut static_attachments = std::mem::take(&mut self.scratch_static_attachments);
        static_attachments.clear();
        for idx in 0..self.placed_models.len() {
            let (
                world_pos,
                skmd_idx,
                part_idx,
                model_matrix,
                anim_index,
                frame_offset,
                animated,
                primary_color,
                secondary_color,
            ) = {
                let p = &self.placed_models[idx];
                (
                    p.world_pos,
                    p.skmd_idx,
                    p.part_idx,
                    p.model_matrix,
                    p.anim_index,
                    p.frame_offset,
                    p.animated,
                    p.primary_color,
                    p.secondary_color,
                )
            };
            let dx = world_pos[0] - cam_target[0];
            let dz = world_pos[2] - cam_target[2];
            if dx * dx + dz * dz > cull_radius_sq {
                continue;
            }
            let bounds = self.ensure_part_bounds(skmd_idx, part_idx);
            let scale = mat4_max_scale(&model_matrix);
            let bound_center = transform_point_mat4(&model_matrix, bounds.center);
            let bound_radius = bounds.mesh_radius * scale * 1.25 + 1.0;
            let in_camera = camera_frustum.intersects_sphere(bound_center, bound_radius);
            let in_shadow = shadow_frustum.intersects_sphere(bound_center, bound_radius);
            if !in_camera && !in_shadow {
                continue;
            }
            uses_sim_tick |= animated;
            let frame = if animated {
                sim_tick as usize + frame_offset
            } else {
                0
            };
            let (key, hit) = self.skmd_cache[skmd_idx].ensure_pose_quantized(
                device,
                &self.m3_model_renderer,
                part_idx,
                anim_index,
                frame as f32,
                false,
                frame_id,
                &mut self.scratch_verts,
                &mut self.scratch_bones,
                &mut self.scratch_skan_world,
                &mut self.scratch_qv,
            );
            if hit {
                self.pose_cache_hits = self.pose_cache_hits.wrapping_add(1);
            } else {
                self.pose_cache_misses = self.pose_cache_misses.wrapping_add(1);
            }
            if let Some(part) = self.skmd_cache[skmd_idx].parts.get(part_idx) {
                let entry = VisibleModelEntry {
                    skmd_idx,
                    part_idx,
                    pose_ref: PoseBufferRef::Cached(key),
                    alpha_tested: part.gpu.alpha_tested,
                    uniforms: M3ModelUniforms::from_matrix(model_matrix),
                    shadow_anchor: None,
                };
                if in_camera {
                    visible_scenery.push(entry);
                }
                if in_shadow {
                    shadow_static.push(entry);
                }
                if !part.skmd_attachments.is_empty() {
                    static_attachments.push((
                        skmd_idx,
                        part_idx,
                        key,
                        model_matrix,
                        primary_color,
                        secondary_color,
                        idx,
                        in_camera,
                        in_shadow,
                    ));
                }
            }
        }

        for (skmd_idx, part_idx, pose_key, matrix, pcol, scol, seed, in_camera, in_shadow) in
            static_attachments.drain(..)
        {
            uses_sim_tick |= self.emit_attached_skmds(
                device,
                queue,
                &map.archive,
                DynamicEffectOwner::Placed(seed),
                skmd_idx,
                part_idx,
                PoseBufferRef::Cached(pose_key),
                matrix,
                matrix,
                matrix,
                None,
                pcol,
                scol,
                &[],
                None,
                seed,
                sim_tick,
                0,
                in_camera.then_some(&mut *visible_scenery),
                in_shadow.then_some(&mut *shadow_static),
                None,
                dynamic_lpgrs,
            );
        }
        self.scratch_static_attachments = static_attachments;
        uses_sim_tick
    }

    fn prepare_snapshot_collect_state(
        &mut self,
        ctx: &CollectVisibleModelsCtx<'_, '_>,
        snap: &M3SimSnapshot,
        interp_prev: Option<&M3SimSnapshot>,
    ) -> bool {
        let queue = ctx.queue;
        let map = ctx.map;

        if let Some(ps) = interp_prev {
            let lookup_key = (ps.tick, ps.projectiles.len());
            if self.prev_proj_lookup_key != Some(lookup_key) {
                self.prev_proj_lookup.clear();
                for (pi, pp) in ps.projectiles.iter().enumerate() {
                    self.prev_proj_lookup.insert(pp.object_index, pi);
                }
                self.prev_proj_lookup_key = Some(lookup_key);
            }
        }

        let new_blood = if snap.blood_marks.len() > self.painted_blood_marks {
            let s = &snap.blood_marks[self.painted_blood_marks..];
            self.painted_blood_marks = snap.blood_marks.len();
            s
        } else {
            if snap.blood_marks.is_empty() {
                self.painted_blood_marks = 0;
            }
            &[]
        };
        let new_stains = if snap.ground_stains.len() > self.painted_ground_stains {
            let s = &snap.ground_stains[self.painted_ground_stains..];
            self.painted_ground_stains = snap.ground_stains.len();
            s
        } else {
            if snap.ground_stains.is_empty() {
                self.painted_ground_stains = 0;
            }
            &[]
        };
        self.paint_stains(queue, map, new_blood, new_stains);
        self.update_footprints(queue, map, snap);

        if self.last_sway_tick.is_some_and(|prev| snap.tick < prev) {
            self.tree_sway.clear();
            self.explosion_tracker.reset();
            self.last_sway_tick = None;
        }
        let new_sway_tick = self.last_sway_tick != Some(snap.tick);
        if new_sway_tick {
            self.last_sway_tick = Some(snap.tick);
            self.scratch_sway_inputs.clear();
            self.scratch_sway_inputs
                .extend(snap.explosions.iter().map(|e| ExplosionWaveInput {
                    slot_index: e.slot_index,
                    alive: e.alive,
                    origin: e.origin,
                    current_radius: e.current_radius,
                    max_radius: e.max_radius,
                    rate_of_expansion: e.rate_of_expansion,
                    damage_min: e.damage_min,
                    damage_delta: e.damage_delta,
                    velocity_scale: e.velocity_scale,
                    flags: e.flags,
                }));
            self.explosion_tracker
                .advance(&self.scratch_sway_inputs, &mut self.scratch_sway_waves);
        }
        new_sway_tick
    }

    fn collect_ragdoll_visual_props(&mut self, ctx: &mut CollectVisibleModelsCtx<'_, '_>) {
        let device = ctx.device;
        let queue = ctx.queue;
        let map = ctx.map;
        let cam_target = ctx.cam_target;
        let cull_radius_sq = ctx.cull_radius_sq;
        let camera_frustum = ctx.camera_frustum;
        let shadow_frustum = ctx.shadow_frustum;
        let frame_id = ctx.frame_id;
        let ragdolls = ctx.ragdolls.as_deref_mut();
        let visible_dynamic: &mut Vec<VisibleModelEntry> = ctx.visible_dynamic;
        let shadow_dynamic: &mut Vec<VisibleModelEntry> = ctx.shadow_dynamic;
        let dynamic_lpgrs: &mut Vec<DynamicBoneEffect> = ctx.dynamic_lpgrs;
        let pending_visual_lpgrs: &mut Vec<PendingVisualLpgr> = ctx.pending_visual_lpgrs;

        if let Some(rm) = ragdolls {
            let mut visual_props = std::mem::take(&mut self.scratch_visual_props);
            visual_props.clear();
            visual_props.extend(rm.visual_props());
            for vp in visual_props.drain(..) {
                let dx = vp.world_pos[0] - cam_target[0];
                let dz = vp.world_pos[2] - cam_target[2];
                if dx * dx + dz * dz > cull_radius_sq {
                    continue;
                }
                const COARSE_PROP_RADIUS: f32 = 8.0;
                let coarse_in_cam =
                    camera_frustum.intersects_sphere(vp.world_pos, COARSE_PROP_RADIUS);
                let coarse_in_shadow =
                    shadow_frustum.intersects_sphere(vp.world_pos, COARSE_PROP_RADIUS);
                if !coarse_in_cam && !coarse_in_shadow {
                    continue;
                }
                let (pcol, scol) =
                    self.resolve_unit_team_colors(&map.archive, vp.unit_tag, vp.team_colors);
                let Some(skmd_idx) =
                    self.ensure_skmd(&map.archive, vp.skmd_id, "idle", pcol, scol, device, queue)
                else {
                    continue;
                };
                let (part_idx, default_anim, alpha_tested) = {
                    let cached = &self.skmd_cache[skmd_idx];
                    let part_idx = cached.pick_part_index(vp.req_part, vp.seed);
                    let alpha_tested = cached.parts.get(part_idx).map(|p| p.gpu.alpha_tested);
                    (part_idx, cached.default_anim, alpha_tested)
                };
                let bounds = self.ensure_part_bounds(skmd_idx, part_idx);
                let scale = mat4_max_scale(&vp.world_matrix);
                let bound_center = transform_point_mat4(&vp.world_matrix, bounds.center);
                let world_mesh_radius = bounds.mesh_radius * scale;
                let bound_radius = world_mesh_radius + 0.5;
                let in_camera =
                    coarse_in_cam && camera_frustum.intersects_sphere(bound_center, bound_radius);
                let casts_shadow = world_mesh_radius >= TINY_PROJECTILE_SHADOW_MIN_RADIUS
                    && (vp.is_active || world_mesh_radius >= RESTING_DEBRIS_SHADOW_MIN_RADIUS);
                let in_shadow = casts_shadow
                    && coarse_in_shadow
                    && shadow_frustum.intersects_sphere(bound_center, bound_radius);
                if !in_camera && !in_shadow {
                    continue;
                }
                let pose_ref = PoseBufferRef::Cached(self.ensure_cached_pose(
                    device,
                    skmd_idx,
                    part_idx,
                    Some(default_anim),
                    0.0,
                    false,
                    frame_id,
                ));
                if let Some(alpha_tested) = alpha_tested {
                    let vp_ground_y = map
                        .mesh
                        .mesh
                        .terrain_height_at(
                            f32::from(map.mesh.mesh.cell_width) * 0.5 - vp.world_pos[0],
                            vp.world_pos[2] + f32::from(map.mesh.mesh.cell_height) * 0.5,
                        )
                        .min(vp.world_pos[1]);
                    let entry = VisibleModelEntry {
                        skmd_idx,
                        part_idx,
                        pose_ref,
                        alpha_tested,
                        uniforms: M3ModelUniforms::from_matrix(vp.world_matrix),
                        shadow_anchor: Some(ShadowPerturbAnchor {
                            eval_pos: vp.world_pos,
                            ground_y: vp_ground_y,
                        }),
                    };
                    if in_camera {
                        visible_dynamic.push(entry);
                    }
                    if in_shadow {
                        shadow_dynamic.push(entry);
                    }
                }

                if vp.is_active
                    && let Some(lpgr_tag) = vp.contrail_lpgr
                {
                    dynamic_lpgrs.push(DynamicBoneEffect {
                        owner: DynamicEffectOwner::VisualProp(vp.id),
                        slot: 0x3000,
                        render_world_pos: vp.world_pos,
                        sim_world_pos: vp.world_pos,
                        spawn_prev_world_pos: None,
                        world_vel: None,
                        tag: BoneEffectTag::Lpgr(lpgr_tag),
                        phase: (vp.seed as f32) * 1.13 + 0.29,
                        owner_color: pcol,
                    });
                }
            }
            self.scratch_visual_props = visual_props;
            let vis_blood = rm.drain_pending_blood_marks();
            let vis_stains = rm.drain_pending_ground_stains();
            if !vis_blood.is_empty() || !vis_stains.is_empty() {
                self.paint_stains(queue, map, &vis_blood, &vis_stains);
            }
            pending_visual_lpgrs.extend(rm.drain_pending_lpgrs());
        }
    }
}
