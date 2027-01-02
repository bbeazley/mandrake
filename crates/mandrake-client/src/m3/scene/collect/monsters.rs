use mandrake_m3_render::M3ModelUniforms;
use mandrake_m3_sim::M3SimSnapshot;
use mandrake_view::m3::{SkanPoseBlend, m3_model_matrix_ypr, skan_animation_frame_count};

use super::super::super::effects::{DynamicBoneEffect, DynamicEffectOwner};
use super::super::super::picking::monster_is_hidden_submerged_enemy;
use super::super::super::ragdoll::RagdollResolve;
use super::super::super::skmd::{
    BoneEffectTag, interpolate_monster_transform, interpolate_skan_pose, skan_anim_clamps,
};
use super::super::*;
use super::CollectVisibleModelsCtx;

impl M3GpuScene {
    pub(super) fn collect_monster_models(
        &mut self,
        ctx: &mut CollectVisibleModelsCtx<'_, '_>,
        snap: &M3SimSnapshot,
        interp_prev: Option<&M3SimSnapshot>,
    ) {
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
        let mut ragdolls = ctx.ragdolls.as_deref_mut();
        let local_team = ctx.local_team;
        let visible_dynamic: &mut Vec<VisibleModelEntry> = ctx.visible_dynamic;
        let shadow_dynamic: &mut Vec<VisibleModelEntry> = ctx.shadow_dynamic;
        let dynamic_lpgrs: &mut Vec<DynamicBoneEffect> = ctx.dynamic_lpgrs;

        for m in &snap.monsters {
            if !m.active || monster_is_hidden_submerged_enemy(m, local_team) {
                continue;
            }
            let Some(skmd_id) = m.skmd_tag else {
                continue;
            };
            let prev_m = interp_prev.and_then(|ps| {
                ps.monsters
                    .get(m.monster_index)
                    .filter(|pm| pm.monster_id == m.monster_id && pm.object_index == m.object_index)
            });
            let (world_pos, yaw) = interpolate_monster_transform(&map.mesh.mesh, prev_m, m, alpha);
            let dx = world_pos[0] - cam_target[0];
            let dz = world_pos[2] - cam_target[2];
            if dx * dx + dz * dz > cull_radius_sq {
                continue;
            }
            const COARSE_MONSTER_RADIUS: f32 = 12.0;
            let coarse_in_cam = camera_frustum.intersects_sphere(world_pos, COARSE_MONSTER_RADIUS);
            let coarse_in_shadow =
                shadow_frustum.intersects_sphere(world_pos, COARSE_MONSTER_RADIUS);
            if !coarse_in_cam && !coarse_in_shadow {
                continue;
            }
            let (pcol, scol) =
                self.resolve_unit_team_colors(&map.archive, Some(m.unit_tag), m.team_colors);
            let Some(skmd_idx) =
                self.ensure_skmd(&map.archive, skmd_id, "idle", pcol, scol, device, queue)
            else {
                continue;
            };
            let scale = if m.scale > 0 {
                f32::from(m.scale) / 256.0
            } else {
                1.0
            };
            let part_idx =
                self.skmd_cache[skmd_idx].pick_part_index(m.skmd_part as i16, m.monster_index);
            let bounds = self.ensure_part_bounds(skmd_idx, part_idx);
            let bound_center = [
                world_pos[0],
                world_pos[1] + bounds.center[1] * scale,
                world_pos[2],
            ];
            let horiz_off = bounds.center[0].hypot(bounds.center[2]) * scale;
            let bound_radius = ((bounds.mesh_radius * scale + horiz_off) * 1.5 + 1.5).max(2.5);
            let in_camera =
                coarse_in_cam && camera_frustum.intersects_sphere(bound_center, bound_radius);
            let in_shadow =
                coarse_in_shadow && shadow_frustum.intersects_sphere(bound_center, bound_radius);
            if !in_camera && !in_shadow {
                continue;
            }
            let mut matrix = m3_model_matrix_ypr(world_pos, yaw, 0.0, 0.0, scale);
            let unchanged_from_prev = prev_m.is_none()
                || alpha >= 0.9999
                || prev_m.is_some_and(|pm| {
                    pm.x == m.x && pm.y == m.y && pm.z == m.z && pm.facing == m.facing
                });
            let (sim_world_pos, mut sim_matrix) = if unchanged_from_prev {
                (world_pos, matrix)
            } else {
                let (sp, sy) = interpolate_monster_transform(&map.mesh.mesh, None, m, 1.0);
                (sp, m3_model_matrix_ypr(sp, sy, 0.0, 0.0, scale))
            };
            let mut suppress_attachments = false;
            let mut ragdoll_hidden = false;
            let ragdoll_skinned = if let Some(rm) = ragdolls.as_deref_mut()
                && let Some(part) = self.skmd_cache[skmd_idx].parts.get(part_idx)
            {
                let skan = self.skmd_cache[skmd_idx].skan.as_deref();
                let default_anim = self.skmd_cache[skmd_idx].default_anim;
                let default_frame_count = self.skmd_cache[skmd_idx].default_frame_count;
                let scratch_skan_world = &mut self.scratch_skan_world;
                match rm.resolve_monster_bones(
                    m.monster_index,
                    m.skelmodel_id,
                    skmd_id,
                    part_idx,
                    &part.prepared,
                    |out_live| {
                        let live_pose = if let Some(cur_anim) = m.anim_index {
                            let frame_count = skan.map_or(1, |s| {
                                skan_animation_frame_count(s, usize::from(cur_anim))
                            });
                            let clamp = skan_anim_clamps(skan, cur_anim);
                            interpolate_skan_pose(
                                prev_m.and_then(|pm| pm.anim_index),
                                prev_m.map_or(m.frame_index, |pm| pm.frame_index),
                                prev_m.map_or(m.frame_frac, |pm| pm.frame_frac),
                                prev_m.and_then(|pm| pm.prev_anim),
                                prev_m.map_or(m.blend_weight, |pm| pm.blend_weight),
                                cur_anim,
                                m.frame_index,
                                m.frame_frac,
                                m.prev_anim,
                                m.prev_frame,
                                m.blend_weight,
                                clamp,
                                frame_count,
                                alpha,
                            )
                        } else {
                            let frame_index = sim_tick as usize
                                + (m.monster_index.wrapping_mul(17) % default_frame_count.max(1));
                            SkanPoseBlend::integer(default_anim, frame_index, false)
                        };
                        part.prepared.evaluate_bones_zup_blended_into(
                            skan,
                            Some(part.skan_bone_map.as_ref()),
                            live_pose,
                            scratch_skan_world,
                            out_live,
                        );
                    },
                    &mut self.scratch_bones,
                ) {
                    RagdollResolve::Hidden => {
                        ragdoll_hidden = true;
                        false
                    }
                    RagdollResolve::Pose {
                        matrix_override,
                        suppress_attachments: sup,
                    } => {
                        suppress_attachments = sup;
                        if let Some(ragdoll_matrix) = matrix_override {
                            matrix = ragdoll_matrix;
                            sim_matrix = ragdoll_matrix;
                        }
                        part.prepared.skin_from_bones_zup_into(
                            &self.scratch_bones,
                            &mut self.scratch_verts,
                            &mut self.scratch_qv,
                        );
                        true
                    }
                    RagdollResolve::Unmanaged => false,
                }
            } else {
                false
            };
            if ragdoll_hidden {
                continue;
            }
            let ragdoll_pose_ref = ragdoll_skinned.then(|| self.push_ragdoll_verts());
            let model_u = M3ModelUniforms::from_matrix(matrix);

            let pose_ref = if let Some(pose_ref) = ragdoll_pose_ref {
                pose_ref
            } else if let Some(cur_anim) = m.anim_index {
                let skan = self.skmd_cache[skmd_idx].skan.as_deref();
                let frame_count =
                    skan.map_or(1, |s| skan_animation_frame_count(s, usize::from(cur_anim)));
                let clamp = skan_anim_clamps(skan, cur_anim);
                let pose = interpolate_skan_pose(
                    prev_m.and_then(|pm| pm.anim_index),
                    prev_m.map_or(m.frame_index, |pm| pm.frame_index),
                    prev_m.map_or(m.frame_frac, |pm| pm.frame_frac),
                    prev_m.and_then(|pm| pm.prev_anim),
                    prev_m.map_or(m.blend_weight, |pm| pm.blend_weight),
                    cur_anim,
                    m.frame_index,
                    m.frame_frac,
                    m.prev_anim,
                    m.prev_frame,
                    m.blend_weight,
                    clamp,
                    frame_count,
                    alpha,
                );
                self.skin_or_cache_pose(device, skmd_idx, part_idx, pose, frame_id)
            } else {
                let default_anim = self.skmd_cache[skmd_idx].default_anim;
                let default_frame_count = self.skmd_cache[skmd_idx].default_frame_count;
                let frame_index = sim_tick as usize
                    + (m.monster_index.wrapping_mul(17) % default_frame_count.max(1));
                PoseBufferRef::Cached(self.ensure_cached_pose(
                    device,
                    skmd_idx,
                    part_idx,
                    Some(default_anim),
                    frame_index as f32,
                    false,
                    frame_id,
                ))
            };
            let monster_shadow_anchor = Some(ShadowPerturbAnchor {
                eval_pos: world_pos,
                ground_y: world_pos[1],
            });
            if let Some(alpha_tested) = self.skmd_cache[skmd_idx]
                .parts
                .get(part_idx)
                .map(|p| p.gpu.alpha_tested)
            {
                let entry = VisibleModelEntry {
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    alpha_tested,
                    uniforms: model_u,
                    shadow_anchor: monster_shadow_anchor,
                };
                if in_camera {
                    visible_dynamic.push(entry);
                }
                if in_shadow {
                    shadow_dynamic.push(entry);
                }
            }

            let owner = if m.skelmodel_id != 0 {
                DynamicEffectOwner::SkelModel(m.skelmodel_id)
            } else {
                DynamicEffectOwner::Monster(m.monster_id)
            };
            let effect_seed = if m.skelmodel_id != 0 {
                m.skelmodel_id as usize
            } else {
                m.monster_index
            };
            self.collect_part_lpgrs(
                owner,
                0,
                skmd_idx,
                part_idx,
                pose_ref,
                matrix,
                sim_matrix,
                None,
                effect_seed,
                pcol,
                dynamic_lpgrs,
            );
            if m.alive
                && let Some(lpgr_tag) = self.resolve_mons_ambient_lpgr(&map.archive, m.mons_tag)
            {
                dynamic_lpgrs.push(DynamicBoneEffect {
                    owner,
                    slot: 0x1000,
                    render_world_pos: world_pos,
                    sim_world_pos,
                    spawn_prev_world_pos: None,
                    world_vel: None,
                    tag: BoneEffectTag::Lpgr(lpgr_tag),
                    phase: (effect_seed as f32) * 1.73 + 0.37,
                    owner_color: pcol,
                });
            }

            if !suppress_attachments {
                self.emit_attached_skmds(
                    device,
                    queue,
                    &map.archive,
                    owner,
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    matrix,
                    matrix,
                    sim_matrix,
                    None,
                    pcol,
                    scol,
                    &m.attached_skmd_parts,
                    Some(&m.attached_skmds),
                    effect_seed,
                    sim_tick,
                    0,
                    in_camera.then_some(&mut *visible_dynamic),
                    in_shadow.then_some(&mut *shadow_dynamic),
                    monster_shadow_anchor,
                    dynamic_lpgrs,
                );
            }
        }
    }
}
