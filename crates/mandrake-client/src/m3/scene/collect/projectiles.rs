use mandrake_m3_render::M3ModelUniforms;
use mandrake_m3_sim::{M3ProjectileSnapshot, M3SimSnapshot};
use mandrake_view::m3::{m3_model_matrix_ypr, skan_animation_frame_count};

use super::super::super::effects::{DynamicBoneEffect, DynamicEffectOwner};
use super::super::super::ragdoll::RagdollResolve;
use super::super::super::skmd::{
    ProjectileTransform, interpolate_projectile_transform, interpolate_skan_pose,
    m3_fixed_to_world, skan_anim_clamps,
};
use super::super::*;
use super::CollectVisibleModelsCtx;

struct ResolvedProjectileModel<'a> {
    world_pos: [f32; 3],
    scale: f32,
    fade_alpha: f32,
    fade_t: f32,
    pcol: Option<[u8; 3]>,
    scol: Option<[u8; 3]>,
    skmd_idx: usize,
    part_idx: usize,
    effect_seed: usize,
    in_camera: bool,
    in_shadow: bool,
    alpha_tested_opt: Option<bool>,
    has_lpgr_attachments: bool,
    has_skmd_attachments: bool,
    base_matrix: [[f32; 4]; 4],
    sim_base_matrix: [[f32; 4]; 4],
    spawn_prev_delta: Option<[f32; 3]>,
    xform: ProjectileTransform,
    prev_p: Option<&'a M3ProjectileSnapshot>,
}

impl M3GpuScene {
    pub(super) fn collect_projectile_models(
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
        let visible_dynamic: &mut Vec<VisibleModelEntry> = ctx.visible_dynamic;
        let shadow_dynamic: &mut Vec<VisibleModelEntry> = ctx.shadow_dynamic;
        let visible_translucent: &mut Vec<VisibleModelEntry> = ctx.visible_translucent;
        let dynamic_lpgrs: &mut Vec<DynamicBoneEffect> = ctx.dynamic_lpgrs;

        for (proj_idx, p) in snap.projectiles.iter().enumerate() {
            let Some(skmd_id) = p.skmd_tag else {
                continue;
            };
            let resting_unshaded = p.vx == 0 && p.vy == 0 && p.vz == 0 && p.fade_counter < 0;
            let cached_proj = if resting_unshaded {
                self.proj_transform_cache
                    .get(p.object_index)
                    .copied()
                    .flatten()
                    .filter(|c| {
                        c.object_generation == p.object_generation
                            && c.x == p.x
                            && c.y == p.y
                            && c.z == p.z
                            && c.facing == p.facing
                            && c.pitch == p.pitch
                            && c.roll == p.roll
                            && c.scale == p.scale
                            && c.skmd_tag == skmd_id
                            && c.skmd_part == p.skmd_part
                            && c.unit_tag == p.unit_tag
                            && c.team_colors == p.team_colors
                            && c.skelmodel_id == p.skelmodel_id
                            && (snap.tick > c.stable_tick || alpha >= 0.9999)
                    })
            } else {
                None
            };

            let resolved = if let Some(c) = cached_proj {
                let dx = c.world_pos[0] - cam_target[0];
                let dz = c.world_pos[2] - cam_target[2];
                if dx * dx + dz * dz > cull_radius_sq {
                    continue;
                }
                let bound_radius = c.bound_radius + if ragdolls.is_some() { 1.5 } else { 0.0 };
                let in_camera = camera_frustum.intersects_sphere(c.world_pos, bound_radius);
                let in_shadow =
                    c.casts_shadow && shadow_frustum.intersects_sphere(c.world_pos, bound_radius);
                if !in_camera && !in_shadow {
                    continue;
                }
                let effect_seed = if p.skelmodel_id != 0 {
                    p.skelmodel_id as usize
                } else {
                    proj_idx
                };
                ResolvedProjectileModel {
                    world_pos: c.world_pos,
                    scale: c.scale_f,
                    fade_alpha: 1.0,
                    fade_t: 0.0,
                    pcol: c.primary_color,
                    scol: c.secondary_color,
                    skmd_idx: c.skmd_idx,
                    part_idx: c.part_idx,
                    effect_seed,
                    in_camera,
                    in_shadow,
                    alpha_tested_opt: Some(c.alpha_tested),
                    has_lpgr_attachments: c.has_lpgr_attachments,
                    has_skmd_attachments: c.has_skmd_attachments,
                    base_matrix: c.uniforms.model_matrix,
                    sim_base_matrix: c.uniforms.model_matrix,
                    spawn_prev_delta: None,
                    xform: ProjectileTransform {
                        pos: c.world_pos,
                        yaw: c.yaw,
                        pitch: c.pitch_rad,
                        roll: c.roll_rad,
                    },
                    prev_p: Some(p),
                }
            } else {
                let prev_p = interp_prev.and_then(|ps| {
                    let &pi = self.prev_proj_lookup.get(&p.object_index)?;
                    ps.projectiles.get(pi).filter(|pp| {
                        pp.proj_tag == p.proj_tag && pp.object_generation == p.object_generation
                    })
                });
                let xform = interpolate_projectile_transform(&map.mesh.mesh, prev_p, p, alpha);
                let mut world_pos = xform.pos;
                let base_scale = if p.scale > 0 {
                    f32::from(p.scale) / 256.0
                } else {
                    1.0
                };
                let mut scale = base_scale;
                let mut fade_alpha = 1.0f32;
                let mut fade_t = 0.0f32;
                if p.fade_counter >= 0 {
                    let prev_fade = prev_p
                        .filter(|pp| pp.fade_counter >= 0)
                        .map_or(f32::from(p.fade_counter), |pp| f32::from(pp.fade_counter));
                    let fade_f = prev_fade + (f32::from(p.fade_counter) - prev_fade) * alpha;
                    fade_t = (fade_f * 0.025).clamp(0.0, 1.0);
                    let remain = 1.0 - fade_t;
                    scale *= remain;
                    fade_alpha = remain;
                    if let Some(tp) = snap.tain_pos {
                        let tain_world = m3_fixed_to_world(&map.mesh.mesh, tp[0], tp[1], tp[2]);
                        world_pos[0] += (tain_world[0] - world_pos[0]) * fade_t;
                        world_pos[1] += (tain_world[1] - world_pos[1]) * fade_t;
                        world_pos[2] += (tain_world[2] - world_pos[2]) * fade_t;
                    }
                }
                let dx = world_pos[0] - cam_target[0];
                let dz = world_pos[2] - cam_target[2];
                if dx * dx + dz * dz > cull_radius_sq {
                    continue;
                }
                const COARSE_PROJ_RADIUS: f32 = 8.0;
                let coarse_in_cam = camera_frustum.intersects_sphere(world_pos, COARSE_PROJ_RADIUS);
                let coarse_in_shadow =
                    shadow_frustum.intersects_sphere(world_pos, COARSE_PROJ_RADIUS);
                if !coarse_in_cam && !coarse_in_shadow {
                    continue;
                }
                let (pcol, scol) =
                    self.resolve_unit_team_colors(&map.archive, p.unit_tag, p.team_colors);
                let Some(skmd_idx) =
                    self.ensure_skmd(&map.archive, skmd_id, "", pcol, scol, device, queue)
                else {
                    continue;
                };
                let effect_seed = if p.skelmodel_id != 0 {
                    p.skelmodel_id as usize
                } else {
                    proj_idx
                };
                let part_idx =
                    self.skmd_cache[skmd_idx].pick_part_index(p.skmd_part as i16, effect_seed);
                let bounds = self.ensure_part_bounds(skmd_idx, part_idx);
                let world_mesh_radius = bounds.mesh_radius * scale;
                let base_bound_radius = bounds.origin_radius * scale + 0.5;
                let bound_radius = base_bound_radius + if ragdolls.is_some() { 1.5 } else { 0.0 };
                let in_camera =
                    coarse_in_cam && camera_frustum.intersects_sphere(world_pos, bound_radius);
                let casts_shadow = projectile_casts_shadow(p, world_mesh_radius, fade_alpha);
                let in_shadow = casts_shadow
                    && coarse_in_shadow
                    && shadow_frustum.intersects_sphere(world_pos, bound_radius);
                if !in_camera && !in_shadow {
                    continue;
                }
                let (alpha_tested_opt, has_lpgr_attachments, has_skmd_attachments) = self
                    .skmd_cache[skmd_idx]
                    .parts
                    .get(part_idx)
                    .map_or((None, false, false), |part| {
                        (
                            Some(part.gpu.alpha_tested),
                            !part.lpgr_attachments.is_empty(),
                            !part.skmd_attachments.is_empty(),
                        )
                    });
                let base_matrix =
                    m3_model_matrix_ypr(world_pos, xform.yaw, xform.pitch, xform.roll, scale);
                let stationary_uninterpolated = p.fade_counter < 0
                    && (alpha >= 0.9999
                        || (prev_p.is_none() && p.vx == 0 && p.vy == 0 && p.vz == 0)
                        || prev_p.is_some_and(|pp| {
                            pp.x == p.x
                                && pp.y == p.y
                                && pp.z == p.z
                                && pp.facing == p.facing
                                && pp.pitch == p.pitch
                                && pp.roll == p.roll
                        }));
                let (sim_world_pos, sim_base_matrix) = if stationary_uninterpolated {
                    (world_pos, base_matrix)
                } else {
                    let sim_xform = interpolate_projectile_transform(&map.mesh.mesh, None, p, 1.0);
                    let mut sim_world_pos = sim_xform.pos;
                    let mut sim_scale = base_scale;
                    if p.fade_counter >= 0 {
                        let sim_fade_t = (f32::from(p.fade_counter) * 0.025).clamp(0.0, 1.0);
                        sim_scale *= 1.0 - sim_fade_t;
                        if let Some(tp) = snap.tain_pos {
                            let tain_world = m3_fixed_to_world(&map.mesh.mesh, tp[0], tp[1], tp[2]);
                            sim_world_pos[0] += (tain_world[0] - sim_world_pos[0]) * sim_fade_t;
                            sim_world_pos[1] += (tain_world[1] - sim_world_pos[1]) * sim_fade_t;
                            sim_world_pos[2] += (tain_world[2] - sim_world_pos[2]) * sim_fade_t;
                        }
                    }
                    (
                        sim_world_pos,
                        m3_model_matrix_ypr(
                            sim_world_pos,
                            sim_xform.yaw,
                            sim_xform.pitch,
                            sim_xform.roll,
                            sim_scale,
                        ),
                    )
                };
                let spawn_prev_delta = if prev_p.is_none()
                    && p.fade_counter < 0
                    && (p.vx != 0 || p.vy != 0 || p.vz != 0)
                {
                    let p0 = interpolate_projectile_transform(&map.mesh.mesh, None, p, 0.0).pos;
                    Some([
                        sim_world_pos[0] - p0[0],
                        sim_world_pos[1] - p0[1],
                        sim_world_pos[2] - p0[2],
                    ])
                } else {
                    None
                };
                if resting_unshaded
                    && let Some(alpha_tested) = alpha_tested_opt
                    && prev_p.is_none_or(|pp| {
                        pp.x == p.x
                            && pp.y == p.y
                            && pp.z == p.z
                            && pp.facing == p.facing
                            && pp.pitch == p.pitch
                            && pp.roll == p.roll
                    })
                {
                    if self.proj_transform_cache.len() <= p.object_index {
                        self.proj_transform_cache.resize(p.object_index + 1, None);
                    }
                    self.proj_transform_cache[p.object_index] = Some(CachedProjectileTransform {
                        object_generation: p.object_generation,
                        x: p.x,
                        y: p.y,
                        z: p.z,
                        facing: p.facing,
                        pitch: p.pitch,
                        roll: p.roll,
                        scale: p.scale,
                        skmd_tag: skmd_id,
                        skmd_part: p.skmd_part,
                        unit_tag: p.unit_tag,
                        team_colors: p.team_colors,
                        skelmodel_id: p.skelmodel_id,
                        stable_tick: snap.tick,
                        skmd_idx,
                        part_idx,
                        alpha_tested,
                        has_lpgr_attachments,
                        has_skmd_attachments,
                        world_pos,
                        yaw: xform.yaw,
                        pitch_rad: xform.pitch,
                        roll_rad: xform.roll,
                        scale_f: scale,
                        bound_radius: base_bound_radius,
                        casts_shadow,
                        uniforms: M3ModelUniforms::from_matrix(base_matrix),
                        primary_color: pcol,
                        secondary_color: scol,
                    });
                }
                ResolvedProjectileModel {
                    world_pos,
                    scale,
                    fade_alpha,
                    fade_t,
                    pcol,
                    scol,
                    skmd_idx,
                    part_idx,
                    effect_seed,
                    in_camera,
                    in_shadow,
                    alpha_tested_opt,
                    has_lpgr_attachments,
                    has_skmd_attachments,
                    base_matrix,
                    sim_base_matrix,
                    spawn_prev_delta,
                    xform,
                    prev_p,
                }
            };

            let ResolvedProjectileModel {
                world_pos,
                scale,
                fade_alpha,
                fade_t,
                pcol,
                scol,
                skmd_idx,
                part_idx,
                effect_seed,
                in_camera,
                in_shadow,
                alpha_tested_opt,
                has_lpgr_attachments,
                has_skmd_attachments,
                base_matrix,
                sim_base_matrix,
                spawn_prev_delta,
                xform,
                prev_p,
            } = resolved;

            let mut matrix_override_opt: Option<[[f32; 4]; 4]> = None;
            let mut suppress_attachments = false;
            let mut ragdoll_hidden = false;
            let ragdoll_skinned = if let Some(rm) = ragdolls.as_deref_mut()
                && let Some(part) = self.skmd_cache[skmd_idx].parts.get(part_idx)
            {
                match rm.resolve_projectile_bones(
                    (p.object_index, p.object_generation),
                    skmd_id,
                    part_idx,
                    &part.prepared,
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
                        if let Some(mut ragdoll_matrix) = matrix_override {
                            if p.fade_counter >= 0 {
                                for col in ragdoll_matrix.iter_mut().take(3) {
                                    for entry in col.iter_mut().take(3) {
                                        *entry *= fade_alpha;
                                    }
                                }
                                if let Some(tp) = snap.tain_pos {
                                    let tain_world =
                                        m3_fixed_to_world(&map.mesh.mesh, tp[0], tp[1], tp[2]);
                                    for axis in 0..3 {
                                        ragdoll_matrix[3][axis] +=
                                            (tain_world[axis] - ragdoll_matrix[3][axis]) * fade_t;
                                    }
                                }
                            }
                            matrix_override_opt = Some(ragdoll_matrix);
                        }
                        part.prepared.skin_from_bones_zup_into(
                            &self.scratch_bones,
                            &mut self.scratch_verts,
                            &mut self.scratch_qv,
                        );
                        true
                    }
                    RagdollResolve::Unmanaged => {
                        if p.fade_counter < 0
                            && let Some((_smoothed_pos, smoothed_mat)) = rm
                                .resolve_sim_projectile_matrix_opt(
                                    &map.archive,
                                    &map.mesh,
                                    prev_p,
                                    p,
                                    &xform,
                                    alpha,
                                    scale,
                                )
                        {
                            matrix_override_opt = Some(smoothed_mat);
                        }
                        false
                    }
                }
            } else {
                false
            };
            if ragdoll_hidden {
                continue;
            }
            let matrix = matrix_override_opt.unwrap_or(base_matrix);
            let sim_matrix = matrix_override_opt.unwrap_or(sim_base_matrix);
            let lpgr_spawn_prev_delta = if matrix_override_opt.is_some() {
                None
            } else {
                spawn_prev_delta
            };
            let ragdoll_pose_ref = ragdoll_skinned.then(|| self.push_ragdoll_verts());
            let mut model_u = M3ModelUniforms::from_matrix(matrix);
            model_u.tint[3] = fade_alpha;
            let pose_ref = if let Some(pose_ref) = ragdoll_pose_ref {
                pose_ref
            } else if let Some(cur_anim) = p.anim_index {
                let skan = self.skmd_cache[skmd_idx].skan.as_deref();
                let frame_count =
                    skan.map_or(1, |s| skan_animation_frame_count(s, usize::from(cur_anim)));
                let clamp = p.anim_clamped || skan_anim_clamps(skan, cur_anim);
                let pose = interpolate_skan_pose(
                    prev_p.and_then(|pp| pp.anim_index),
                    prev_p.map_or(p.frame_index, |pp| pp.frame_index),
                    prev_p.map_or(p.frame_frac, |pp| pp.frame_frac),
                    prev_p.and_then(|pp| pp.prev_anim),
                    prev_p.map_or(p.blend_weight, |pp| pp.blend_weight),
                    cur_anim,
                    p.frame_index,
                    p.frame_frac,
                    p.prev_anim,
                    p.prev_frame,
                    p.blend_weight,
                    clamp,
                    frame_count,
                    alpha,
                );
                self.skin_or_cache_pose(device, skmd_idx, part_idx, pose, frame_id)
            } else {
                let default_anim = self.skmd_cache[skmd_idx].default_anim;
                let default_frame_count = self.skmd_cache[skmd_idx].default_frame_count;
                let frame = if default_frame_count > 1 {
                    sim_tick as usize + proj_idx * 7
                } else {
                    0
                };
                PoseBufferRef::Cached(self.ensure_cached_pose(
                    device,
                    skmd_idx,
                    part_idx,
                    Some(default_anim),
                    frame as f32,
                    p.anim_clamped,
                    frame_id,
                ))
            };
            let proj_ground_y = map
                .mesh
                .mesh
                .terrain_height_at(
                    f32::from(map.mesh.mesh.cell_width) * 0.5 - world_pos[0],
                    world_pos[2] + f32::from(map.mesh.mesh.cell_height) * 0.5,
                )
                .min(world_pos[1]);
            let proj_shadow_anchor = Some(ShadowPerturbAnchor {
                eval_pos: world_pos,
                ground_y: proj_ground_y,
            });
            if let Some(alpha_tested) = alpha_tested_opt {
                let entry = VisibleModelEntry {
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    alpha_tested,
                    uniforms: model_u,
                    shadow_anchor: proj_shadow_anchor,
                };
                if fade_alpha < 0.999 {
                    if in_camera {
                        visible_translucent.push(entry);
                    }
                } else {
                    if in_camera {
                        visible_dynamic.push(entry);
                    }
                    if in_shadow {
                        shadow_dynamic.push(entry);
                    }
                }
            }

            let owner = if p.skelmodel_id != 0 {
                DynamicEffectOwner::SkelModel(p.skelmodel_id)
            } else {
                DynamicEffectOwner::Projectile(p.object_index)
            };
            let prev_lpgr_len = dynamic_lpgrs.len();
            if has_lpgr_attachments {
                self.collect_part_lpgrs(
                    owner,
                    0,
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    matrix,
                    sim_matrix,
                    lpgr_spawn_prev_delta,
                    effect_seed,
                    pcol,
                    dynamic_lpgrs,
                );
            }

            if !suppress_attachments && (has_skmd_attachments || !p.attached_skmds.is_empty()) {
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
                    lpgr_spawn_prev_delta,
                    pcol,
                    scol,
                    &p.attached_skmd_parts,
                    Some(&p.attached_skmds),
                    effect_seed,
                    sim_tick,
                    0,
                    in_camera.then_some(&mut *visible_dynamic),
                    in_shadow.then_some(&mut *shadow_dynamic),
                    proj_shadow_anchor,
                    dynamic_lpgrs,
                );
            }
            if dynamic_lpgrs.len() > prev_lpgr_len {
                let proj_vel = [
                    -(f32::from(p.vx) / 512.0) * 30.0,
                    (f32::from(p.vz) / 512.0) * 30.0,
                    (f32::from(p.vy) / 512.0) * 30.0,
                ];
                for eff in &mut dynamic_lpgrs[prev_lpgr_len..] {
                    eff.world_vel = Some(proj_vel);
                }
            }
        }
    }
}
