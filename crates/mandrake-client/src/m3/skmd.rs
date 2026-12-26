use std::collections::HashMap;
use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_m3_render::tree_sway::SkmdSwayMesh;
use mandrake_m3_render::{M3GpuStaticPart, M3ModelRenderer};
pub(super) use mandrake_m3_render::{TxstBindGroupCache, upload_skmd_part_pose};
use mandrake_m3_sim::{M3MonsterSnapshot, M3ProjectileSnapshot};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{SkanTag, SkmdTag};
use mandrake_view::m3::{
    PreparedSkmdPart, RagdollRig, SkanPoseBlend, resolve_skan_state_anim,
    skan_animation_frame_count,
};
use mandrake_view::model::ModelVertex;

use super::map::tag_data;

pub(super) const MAX_CACHED_POSES_PER_SKMD: usize = 1024;
pub(super) const POSE_SUBFRAME_STEPS: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct SkmdPoseKey {
    pub(super) part_idx: usize,
    pub(super) anim_index: Option<usize>,
    pub(super) q_frame: u32,
}

pub(super) fn quantize_pose_frame(frame: f32, frame_count: usize, clamp: bool) -> u32 {
    if frame_count <= 1 || !frame.is_finite() {
        return 0;
    }
    let steps = POSE_SUBFRAME_STEPS;
    if clamp {
        let max_q = ((frame_count - 1) as u32).saturating_mul(steps);
        let f = frame.clamp(0.0, (frame_count - 1) as f32);
        ((f * steps as f32).round() as u32).min(max_q)
    } else {
        let total_q = (frame_count as u32).saturating_mul(steps);
        if total_q == 0 {
            return 0;
        }
        let f = frame.rem_euclid(frame_count as f32);
        ((f * steps as f32).round() as u32) % total_q
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) enum BoneEffectTag {
    Lpgr(FourCC),
    Loli(FourCC),
}

pub(super) struct CachedSkmdPart {
    pub(super) prepared: Arc<PreparedSkmdPart>,
    pub(super) sway_mesh: Option<SkmdSwayMesh>,
    pub(super) skan_bone_map: Arc<[Option<usize>]>,
    pub(super) ragdoll_rig: Option<Arc<RagdollRig>>,
    pub(super) gpu: M3GpuStaticPart,
    pub(super) pending_txst_key: Option<mandrake_m3_render::TxstBindGroupKey>,
    pub(super) weight: u32,
    pub(super) skmd_attachments: Vec<(usize, FourCC)>,
    pub(super) lpgr_attachments: Vec<(usize, BoneEffectTag)>,
}

pub(super) struct CachedSkmdPose {
    pub(super) buffer: wgpu::Buffer,
    pub(super) all_bones: Vec<[[f32; 4]; 4]>,
    pub(super) attach_bones: Vec<[[f32; 4]; 4]>,
    pub(super) lpgr_bones: Vec<[[f32; 4]; 4]>,
    pub(super) last_used_frame: u64,
}

pub(super) struct BoneAttachment {
    pub(super) local_pos: [f32; 3],
    pub(super) tag: BoneEffectTag,
}

pub(super) struct CachedSkmd {
    pub(super) skmd_id: FourCC,
    pub(super) skan: Option<Arc<SkanTag>>,
    pub(super) parts: Vec<CachedSkmdPart>,
    pub(super) attachments: Vec<BoneAttachment>,
    pub(super) default_anim: usize,
    pub(super) default_frame_count: usize,
    pub(super) pose_cache: HashMap<SkmdPoseKey, CachedSkmdPose>,
}

impl CachedSkmd {
    pub(super) fn pick_part_index(&self, sequence_index: i16, seed: usize) -> usize {
        if self.parts.len() <= 1 {
            return 0;
        }
        if sequence_index >= 0 && (sequence_index as usize) < self.parts.len() {
            return sequence_index as usize;
        }
        let total: u32 = self.parts.iter().map(|p| p.weight).sum();
        if total == 0 {
            return seed % self.parts.len();
        }
        let mut target = (seed.wrapping_mul(2_654_435_761) as u32) % total;
        for (i, part) in self.parts.iter().enumerate() {
            if target < part.weight {
                return i;
            }
            target -= part.weight;
        }
        0
    }

    pub(super) fn pose_key_for(
        &self,
        part_idx: usize,
        anim_index: Option<usize>,
        frame: f32,
        clamp: bool,
    ) -> SkmdPoseKey {
        if let Some(anim_index) = anim_index
            && let Some(skan) = &self.skan
        {
            let count = skan_animation_frame_count(skan, anim_index);
            if count > 0 {
                return SkmdPoseKey {
                    part_idx,
                    anim_index: Some(anim_index),
                    q_frame: quantize_pose_frame(frame, count, clamp),
                };
            }
        }
        SkmdPoseKey {
            part_idx,
            anim_index: None,
            q_frame: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure_pose_quantized(
        &mut self,
        device: &wgpu::Device,
        renderer: &M3ModelRenderer,
        part_idx: usize,
        anim_index: Option<usize>,
        frame: f32,
        clamp: bool,
        frame_id: u64,
        scratch_verts: &mut Vec<ModelVertex>,
        scratch_bones: &mut Vec<[[f32; 4]; 4]>,
        scratch_skan_world: &mut Vec<[[f32; 4]; 4]>,
        scratch_qv: &mut Vec<[f32; 4]>,
    ) -> (SkmdPoseKey, bool) {
        let key = self.pose_key_for(part_idx, anim_index, frame, clamp);
        if let Some(entry) = self.pose_cache.get_mut(&key) {
            entry.last_used_frame = frame_id;
            return (key, true);
        }
        let Some(part) = self.parts.get(part_idx) else {
            return (key, false);
        };
        if self.pose_cache.len() >= MAX_CACHED_POSES_PER_SKMD {
            // Never evict poses already referenced during the current render frame.
            if let Some(lru_key) = self
                .pose_cache
                .iter()
                .filter(|(_, pose)| pose.last_used_frame < frame_id)
                .min_by_key(|(_, pose)| pose.last_used_frame)
                .map(|(&k, _)| k)
            {
                self.pose_cache.remove(&lru_key);
            }
        }
        let (skan, pose) = match key.anim_index {
            Some(anim_index) => (
                self.skan.as_deref(),
                SkanPoseBlend {
                    anim_index,
                    frame: key.q_frame as f32 / POSE_SUBFRAME_STEPS as f32,
                    clamp,
                    prev_anim: None,
                    blend_weight: 0.0,
                },
            ),
            None => (None, SkanPoseBlend::integer(0, 0, false)),
        };
        part.prepared.skin_pose_into(
            skan,
            skan.map(|_| part.skan_bone_map.as_ref()),
            pose,
            scratch_verts,
            scratch_bones,
            scratch_skan_world,
            scratch_qv,
        );
        let buffer = renderer.upload_vertices(device, scratch_verts);
        let attach_bones = part
            .skmd_attachments
            .iter()
            .filter_map(|&(bi, _)| scratch_bones.get(bi).copied())
            .collect();
        let lpgr_bones = part
            .lpgr_attachments
            .iter()
            .filter_map(|&(bi, _)| scratch_bones.get(bi).copied())
            .collect();
        let all_bones = scratch_bones.clone();
        self.pose_cache.insert(
            key,
            CachedSkmdPose {
                buffer,
                all_bones,
                attach_bones,
                lpgr_bones,
                last_used_frame: frame_id,
            },
        );
        (key, false)
    }
}

pub(super) struct PlacedModel {
    pub(super) skmd_idx: usize,
    pub(super) part_idx: usize,
    pub(super) world_pos: [f32; 3],
    pub(super) model_matrix: [[f32; 4]; 4],
    pub(super) anim_index: Option<usize>,
    pub(super) frame_offset: usize,
    pub(super) animated: bool,
    pub(super) primary_color: Option<[u8; 3]>,
    pub(super) secondary_color: Option<[u8; 3]>,
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn load_skmd_gpu(
    archive: &TagArchive,
    skmd_id: FourCC,
    preferred_state: &str,
    primary_color: Option<[u8; 3]>,
    secondary_color: Option<[u8; 3]>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &M3ModelRenderer,
) -> Option<CachedSkmd> {
    let mut txst_cache = TxstBindGroupCache::default();
    load_skmd_gpu_cached(
        archive,
        skmd_id,
        preferred_state,
        primary_color,
        secondary_color,
        device,
        queue,
        renderer,
        &mut txst_cache,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn load_skmd_gpu_cached(
    archive: &TagArchive,
    skmd_id: FourCC,
    preferred_state: &str,
    primary_color: Option<[u8; 3]>,
    secondary_color: Option<[u8; 3]>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &M3ModelRenderer,
    txst_cache: &mut TxstBindGroupCache,
) -> Option<CachedSkmd> {
    let raw = tag_data(archive, b"skmd", skmd_id)?;
    let skmd = SkmdTag::from_bytes(&raw).ok()?;
    let skan = skmd
        .skan_tag
        .and_then(|id| tag_data(archive, b"skan", id))
        .and_then(|d| SkanTag::from_bytes(&d).ok())
        .map(Arc::new);

    let default_anim = skan
        .as_deref()
        .and_then(|s| resolve_skan_state_anim(s, preferred_state))
        .unwrap_or(0);
    let default_frame_count = skan
        .as_deref()
        .map_or(1, |s| skan_animation_frame_count(s, default_anim).max(1));

    let mut parts = Vec::new();
    let mut attachments = Vec::new();
    let mut pose_cache = HashMap::new();

    for part in &skmd.parts {
        let scale = if part.scale.is_finite() && part.scale > 0.0 {
            part.scale
        } else {
            1.0
        };
        let mut skmd_attachments = Vec::new();
        let mut lpgr_attachments = Vec::new();
        for (bi, bone) in part.bones.iter().enumerate() {
            if let Some(loli_tag) = bone.loli_tag {
                let bp = bone.bind_position;
                attachments.push(BoneAttachment {
                    local_pos: [bp[0] * scale, bp[2] * scale, -bp[1] * scale],
                    tag: BoneEffectTag::Loli(loli_tag),
                });
                lpgr_attachments.push((bi, BoneEffectTag::Loli(loli_tag)));
            }
            if let Some(lpgr_tag) = bone.lpgr_tag {
                let bp = bone.bind_position;
                attachments.push(BoneAttachment {
                    local_pos: [bp[0] * scale, bp[2] * scale, -bp[1] * scale],
                    tag: BoneEffectTag::Lpgr(lpgr_tag),
                });
                lpgr_attachments.push((bi, BoneEffectTag::Lpgr(lpgr_tag)));
            }
            if let Some(child_skmd) = bone.skmd_tag {
                skmd_attachments.push((bi, child_skmd));
            }
        }
        let pending_txst_key = part.texture_stack.and_then(|tid| {
            let key = txst_cache.canonical_txst_key(archive, tid, primary_color, secondary_color);
            txst_cache.is_in_flight(&key).then_some(key)
        });
        let Some(uploaded) = upload_skmd_part_pose(
            archive,
            part,
            skan.as_deref(),
            default_anim,
            0,
            primary_color,
            secondary_color,
            device,
            queue,
            renderer,
            txst_cache,
        ) else {
            continue;
        };
        let attach_mats = skmd_attachments
            .iter()
            .filter_map(|&(bi, _)| uploaded.bones.get(bi).copied())
            .collect();
        let lpgr_mats = lpgr_attachments
            .iter()
            .filter_map(|&(bi, _)| uploaded.bones.get(bi).copied())
            .collect();
        let skan_bone_map: Arc<[Option<usize>]> = skan
            .as_deref()
            .map(|s| uploaded.prepared.build_skan_bone_map(s))
            .unwrap_or_default()
            .into();
        let ragdoll_rig = RagdollRig::from_part(part).map(Arc::new);
        let sway_mesh = SkmdSwayMesh::from_part(part);
        let part_idx = parts.len();
        parts.push(CachedSkmdPart {
            prepared: Arc::new(uploaded.prepared),
            sway_mesh,
            skan_bone_map,
            ragdoll_rig,
            gpu: uploaded.gpu,
            pending_txst_key,
            weight: part.permutation_weight(),
            skmd_attachments,
            lpgr_attachments,
        });
        let init_anim = skan
            .as_deref()
            .filter(|s| skan_animation_frame_count(s, default_anim) > 0)
            .map(|_| default_anim);
        pose_cache.insert(
            SkmdPoseKey {
                part_idx,
                anim_index: init_anim,
                q_frame: 0,
            },
            CachedSkmdPose {
                buffer: uploaded.vertex_buffer,
                all_bones: uploaded.bones,
                attach_bones: attach_mats,
                lpgr_bones: lpgr_mats,
                last_used_frame: 0,
            },
        );
    }
    if parts.is_empty() && attachments.is_empty() {
        return None;
    }

    Some(CachedSkmd {
        skmd_id,
        skan,
        parts,
        attachments,
        default_anim,
        default_frame_count,
        pose_cache,
    })
}

pub(super) fn transform_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

pub(super) const M3_INTERP_TELEPORT_FIXED: i32 = 4 * 512;

pub(super) fn m3_fixed_to_world(
    mesh: &mandrake_tag::mesh::MeshTag,
    x: i32,
    y: i32,
    z: i32,
) -> [f32; 3] {
    m3_fixed_f32_to_world(mesh, x as f32, y as f32, z as f32)
}

pub(super) fn m3_fixed_f32_to_world(
    mesh: &mandrake_tag::mesh::MeshTag,
    x: f32,
    y: f32,
    z: f32,
) -> [f32; 3] {
    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;
    let col = x / 512.0;
    let row = y / 512.0;
    [half_w - col, z / 512.0, row - half_d]
}

pub(super) fn lerp_facing_u16_rad(from: u16, to: u16, alpha: f32) -> f32 {
    let delta = to.wrapping_sub(from) as i16 as f32;
    let facing = (f32::from(from) + delta * alpha).rem_euclid(65536.0);
    (facing / 65536.0) * std::f32::consts::TAU
}

pub(super) fn lerp_angle_i16_rad(from: i16, to: i16, alpha: f32) -> f32 {
    let delta = to.wrapping_sub(from) as f32;
    let angle = f32::from(from) + delta * alpha;
    (angle / 65536.0) * std::f32::consts::TAU
}

pub(super) fn interpolate_fixed_pos(
    mesh: &mandrake_tag::mesh::MeshTag,
    prev: Option<(i32, i32, i32)>,
    cur: (i32, i32, i32),
    alpha: f32,
) -> ([f32; 3], bool) {
    if alpha >= 0.9999 {
        return (m3_fixed_to_world(mesh, cur.0, cur.1, cur.2), false);
    }
    if let Some((px, py, pz)) = prev {
        let dx = cur.0.saturating_sub(px);
        let dy = cur.1.saturating_sub(py);
        let dz = cur.2.saturating_sub(pz);
        if dx.abs() <= M3_INTERP_TELEPORT_FIXED
            && dy.abs() <= M3_INTERP_TELEPORT_FIXED
            && dz.abs() <= M3_INTERP_TELEPORT_FIXED
        {
            let a = alpha.clamp(0.0, 1.0);
            let ix = px as f32 + dx as f32 * a;
            let iy = py as f32 + dy as f32 * a;
            let iz = pz as f32 + dz as f32 * a;
            return (m3_fixed_f32_to_world(mesh, ix, iy, iz), true);
        }
    }
    (m3_fixed_to_world(mesh, cur.0, cur.1, cur.2), false)
}

pub(super) fn interpolate_monster_transform(
    mesh: &mandrake_tag::mesh::MeshTag,
    prev: Option<&M3MonsterSnapshot>,
    cur: &M3MonsterSnapshot,
    alpha: f32,
) -> ([f32; 3], f32) {
    let (pos, smooth) = interpolate_fixed_pos(
        mesh,
        prev.map(|p| (p.x, p.y, p.z)),
        (cur.x, cur.y, cur.z),
        alpha,
    );
    let yaw = if smooth && let Some(p) = prev {
        lerp_facing_u16_rad(p.facing, cur.facing, alpha.clamp(0.0, 1.0))
    } else {
        (f32::from(cur.facing) / 65536.0) * std::f32::consts::TAU
    };
    (pos, yaw)
}

pub(super) struct ProjectileTransform {
    pub(super) pos: [f32; 3],
    pub(super) yaw: f32,
    pub(super) pitch: f32,
    pub(super) roll: f32,
}

pub(super) fn skan_anim_clamps(skan: Option<&SkanTag>, anim_index: u16) -> bool {
    skan.and_then(|s| s.animations.get(usize::from(anim_index)))
        .is_none_or(|a| (a.flags & 0x1) == 0)
}

pub(super) fn interpolate_projectile_transform(
    mesh: &mandrake_tag::mesh::MeshTag,
    prev: Option<&M3ProjectileSnapshot>,
    cur: &M3ProjectileSnapshot,
    alpha: f32,
) -> ProjectileTransform {
    let prev_pos = prev.map(|p| (p.x, p.y, p.z)).or_else(|| {
        (cur.vx != 0 || cur.vy != 0 || cur.vz != 0).then(|| {
            (
                cur.x.saturating_sub(i32::from(cur.vx)),
                cur.y.saturating_sub(i32::from(cur.vy)),
                cur.z.saturating_sub(i32::from(cur.vz)),
            )
        })
    });
    let (pos, smooth) = interpolate_fixed_pos(mesh, prev_pos, (cur.x, cur.y, cur.z), alpha);
    let a = alpha.clamp(0.0, 1.0);
    if smooth && let Some(p) = prev {
        ProjectileTransform {
            pos,
            yaw: lerp_facing_u16_rad(p.facing, cur.facing, a),
            pitch: lerp_angle_i16_rad(p.pitch, cur.pitch, a),
            roll: lerp_angle_i16_rad(p.roll, cur.roll, a),
        }
    } else {
        ProjectileTransform {
            pos,
            yaw: (f32::from(cur.facing) / 65536.0) * std::f32::consts::TAU,
            pitch: (f32::from(cur.pitch) / 65536.0) * std::f32::consts::TAU,
            roll: (f32::from(cur.roll) / 65536.0) * std::f32::consts::TAU,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn interpolate_skan_pose(
    prev_anim: Option<u16>,
    prev_frame: i16,
    prev_frac: f32,
    prev_prev_anim: Option<u16>,
    prev_blend: f32,
    cur_anim: u16,
    cur_frame: i16,
    cur_frac: f32,
    cur_prev_anim: Option<u16>,
    cur_prev_frame: i16,
    cur_blend: f32,
    clamp: bool,
    frame_count: usize,
    alpha: f32,
) -> SkanPoseBlend {
    let a = alpha.clamp(0.0, 1.0);
    let cur_f = cur_frame.max(0) as f32 + cur_frac.clamp(0.0, 1.0);
    let cur_prev = cur_prev_anim.map(|pa| (usize::from(pa), cur_prev_frame.max(0) as usize));
    let max_frame = frame_count.saturating_sub(1) as f32;
    if a >= 0.9999 {
        return SkanPoseBlend {
            anim_index: usize::from(cur_anim),
            frame: if clamp {
                cur_f.clamp(0.0, max_frame)
            } else {
                cur_f
            },
            clamp,
            prev_anim: cur_prev,
            blend_weight: cur_blend.clamp(0.0, 1.0),
        };
    }

    let (frame, blend_weight) = if prev_anim == Some(cur_anim) {
        let prev_f = prev_frame.max(0) as f32 + prev_frac.clamp(0.0, 1.0);
        let fc = frame_count.max(1) as f32;
        let mut delta = cur_f - prev_f;
        if !clamp && delta < -0.5 * fc {
            delta += fc;
        }
        let interp_frame = if (0.0..=4.0).contains(&delta) {
            prev_f + delta * a
        } else {
            cur_f
        };
        let interp_blend = if prev_prev_anim == cur_prev_anim {
            (prev_blend + (cur_blend - prev_blend) * a).clamp(0.0, 1.0)
        } else {
            cur_blend.clamp(0.0, 1.0)
        };
        (interp_frame, interp_blend)
    } else if prev_anim.is_some() && cur_prev_anim == prev_anim && cur_blend > 1e-4 {
        let interp_blend = (1.0 + (cur_blend - 1.0) * a).clamp(0.0, 1.0);
        (cur_f, interp_blend)
    } else {
        (cur_f, cur_blend.clamp(0.0, 1.0))
    };

    SkanPoseBlend {
        anim_index: usize::from(cur_anim),
        frame: if clamp {
            frame.clamp(0.0, max_frame)
        } else {
            frame
        },
        clamp,
        prev_anim: cur_prev,
        blend_weight,
    }
}

#[cfg(test)]
mod tests {
    use super::super::skmd::*;
    use super::super::test_support::*;

    #[test]
    fn quantize_pose_frame_wraps_clamps_and_snaps_quarter_frames() {
        assert_eq!(quantize_pose_frame(0.0, 20, false), 0);
        assert_eq!(quantize_pose_frame(3.0, 20, false), 12);
        assert_eq!(quantize_pose_frame(3.12, 20, false), 12);
        assert_eq!(quantize_pose_frame(3.13, 20, false), 13);
        assert_eq!(quantize_pose_frame(3.37, 20, false), 13);
        assert_eq!(quantize_pose_frame(3.38, 20, false), 14);
        assert_eq!(quantize_pose_frame(19.9, 20, false), 0);
        assert_eq!(quantize_pose_frame(-0.1, 20, false), 0);
        assert_eq!(quantize_pose_frame(19.9, 20, true), 76);
        assert_eq!(quantize_pose_frame(-0.5, 20, true), 0);
        assert_eq!(quantize_pose_frame(f32::NAN, 20, false), 0);
        assert_eq!(quantize_pose_frame(5.5, 1, false), 0);
        assert_eq!(quantize_pose_frame(5.5, 0, true), 0);
    }

    #[test]
    fn monster_motion_and_facing_interpolate_shortest_arc_and_guard_teleports() {
        let map = test_map();
        let mut prev = make_monster(1, 5120, 5120, 0, true, *b"bers");
        prev.z = 512;
        prev.facing = 65000;
        let mut cur = make_monster(1, 5632, 5120, 0, true, *b"bers");
        cur.z = 1024;
        cur.facing = 500;

        let (p0, y0) = interpolate_monster_transform(&map.mesh.mesh, Some(&prev), &cur, 0.0);
        let (pm, ym) = interpolate_monster_transform(&map.mesh.mesh, Some(&prev), &cur, 0.5);
        let (p1, y1) = interpolate_monster_transform(&map.mesh.mesh, Some(&prev), &cur, 1.0);

        let expected_p0 = m3_fixed_to_world(&map.mesh.mesh, prev.x, prev.y, prev.z);
        let expected_p1 = m3_fixed_to_world(&map.mesh.mesh, cur.x, cur.y, cur.z);
        assert!((p0[0] - expected_p0[0]).abs() < 1e-5);
        assert!((p1[0] - expected_p1[0]).abs() < 1e-5);
        assert!((pm[0] - (expected_p0[0] + expected_p1[0]) * 0.5).abs() < 1e-5);
        assert!((pm[1] - (expected_p0[1] + expected_p1[1]) * 0.5).abs() < 1e-5);

        let expected_y0 = (65000.0 / 65536.0) * std::f32::consts::TAU;
        let expected_ym = (65518.0 / 65536.0) * std::f32::consts::TAU;
        let expected_y1 = (500.0 / 65536.0) * std::f32::consts::TAU;
        assert!((y0 - expected_y0).abs() < 1e-4);
        assert!((ym - expected_ym).abs() < 1e-4);
        assert!((y1 - expected_y1).abs() < 1e-4);

        let mut teleported = cur.clone();
        teleported.x = prev.x + M3_INTERP_TELEPORT_FIXED + 100;
        let (pt, _) = interpolate_monster_transform(&map.mesh.mesh, Some(&prev), &teleported, 0.5);
        let expected_pt =
            m3_fixed_to_world(&map.mesh.mesh, teleported.x, teleported.y, teleported.z);
        assert!((pt[0] - expected_pt[0]).abs() < 1e-5);
    }

    #[test]
    fn skan_pose_interpolation_handles_subframe_wrap_and_blend() {
        let p0 = interpolate_skan_pose(
            Some(2),
            3,
            0.25,
            None,
            0.0,
            2,
            3,
            0.75,
            None,
            0,
            0.0,
            false,
            20,
            0.0,
        );
        let pm = interpolate_skan_pose(
            Some(2),
            3,
            0.25,
            None,
            0.0,
            2,
            3,
            0.75,
            None,
            0,
            0.0,
            false,
            20,
            0.5,
        );
        let p1 = interpolate_skan_pose(
            Some(2),
            3,
            0.25,
            None,
            0.0,
            2,
            3,
            0.75,
            None,
            0,
            0.0,
            false,
            20,
            1.0,
        );
        assert!((p0.frame - 3.25).abs() < 1e-5);
        assert!((pm.frame - 3.50).abs() < 1e-5);
        assert!((p1.frame - 3.75).abs() < 1e-5);

        let wrap = interpolate_skan_pose(
            Some(2),
            19,
            0.6,
            None,
            0.0,
            2,
            0,
            0.2,
            None,
            0,
            0.0,
            false,
            20,
            0.5,
        );
        assert!(
            (wrap.frame - 19.9).abs() < 1e-4,
            "expected 19.9 across wrap, got {}",
            wrap.frame
        );

        let xfade = interpolate_skan_pose(
            Some(1),
            5,
            0.0,
            None,
            0.0,
            2,
            0,
            0.1,
            Some(1),
            5,
            0.8,
            false,
            20,
            0.5,
        );
        assert_eq!(xfade.prev_anim, Some((1, 5)));
        assert!((xfade.blend_weight - 0.9).abs() < 1e-4);
    }

    #[test]
    fn projectile_transform_preserves_and_interpolates_pitch_and_roll() {
        let map = test_map();
        let base = M3ProjectileSnapshot {
            object_index: 10,
            object_generation: 1,
            skelmodel_id: 0,
            x: 5120,
            y: 5120,
            z: 256,
            vx: 0,
            vy: 0,
            vz: 0,
            facing: 0x2000,
            pitch: -8192,
            roll: 2048,
            proj_tag: FourCC(*b"boab"),
            skmd_tag: Some(FourCC(*b"arar")),
            skan_tag: None,
            anim_index: None,
            frame_index: 0,
            frame_frac: 0.0,
            prev_anim: None,
            prev_frame: 0,
            blend_weight: 0.0,
            anim_clamped: false,
            skmd_part: 0,
            attached_skmd_parts: Default::default(),
            attached_skmds: Default::default(),
            team_index: None,
            unit_tag: None,
            team_colors: None,
            spri_tag: None,
            scale: 256,
            fade_counter: -1,
        };
        let rest = interpolate_projectile_transform(&map.mesh.mesh, None, &base, 1.0);
        assert!(
            (rest.pitch - (-std::f32::consts::FRAC_PI_4)).abs() < 1e-4,
            "resting projectile must preserve negative impact pitch, got {}",
            rest.pitch
        );
        assert!(
            (rest.roll - (std::f32::consts::FRAC_PI_4 * 0.25)).abs() < 1e-4,
            "resting projectile must preserve roll, got {}",
            rest.roll
        );

        let mut next = base.clone();
        next.pitch = -12288;
        next.roll = -2048;
        let mid = interpolate_projectile_transform(&map.mesh.mesh, Some(&base), &next, 0.5);
        let expected_mid_pitch = (-10240.0 / 65536.0) * std::f32::consts::TAU;
        assert!(
            (mid.pitch - expected_mid_pitch).abs() < 1e-4,
            "expected mid pitch {expected_mid_pitch}, got {}",
            mid.pitch
        );
        assert!(
            mid.roll.abs() < 1e-4,
            "expected mid roll ~0, got {}",
            mid.roll
        );
    }

    #[test]
    fn non_looping_skan_clamps_at_final_frame_without_wrapping_to_zero() {
        let mut skan = SkanTag {
            bones: Vec::new(),
            animations: vec![
                mandrake_tag::m3::SkanAnimation {
                    name: "idle".to_string(),
                    frame_count: 20,
                    flags: 0x1,
                    pos_shift: 0,
                    scale: [1.0; 3],
                    frames: Vec::new(),
                },
                mandrake_tag::m3::SkanAnimation {
                    name: "fireball".to_string(),
                    frame_count: 31,
                    flags: 0x0,
                    pos_shift: 0,
                    scale: [1.0; 3],
                    frames: Vec::new(),
                },
            ],
            states: Vec::new(),
        };
        assert!(!skan_anim_clamps(Some(&skan), 0));
        assert!(skan_anim_clamps(Some(&skan), 1));
        assert!(skan_anim_clamps(Some(&skan), 99));
        assert!(skan_anim_clamps(None, 0));

        let clamp = skan_anim_clamps(Some(&skan), 1);
        let fc = 31usize;
        for &alpha in &[0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let pose = interpolate_skan_pose(
                Some(1),
                29,
                1.0,
                None,
                0.0,
                1,
                30,
                0.666,
                None,
                0,
                0.0,
                clamp,
                fc,
                alpha,
            );
            assert!(pose.clamp);
            assert!(
                (pose.frame - 30.0).abs() < 1e-5,
                "non-looping anim must clamp at fc-1=30.0 at alpha={alpha}, got {}",
                pose.frame
            );
            assert_eq!(
                quantize_pose_frame(pose.frame, fc, pose.clamp),
                30 * POSE_SUBFRAME_STEPS,
                "quantized non-looping final frame must never wrap toward 0"
            );
        }

        skan.animations[1].flags = 0x1;
        assert!(!skan_anim_clamps(Some(&skan), 1));
    }

    #[test]
    fn projectile_transform_backprojects_first_tick_velocity_when_prev_missing() {
        let map = test_map();
        let proj = M3ProjectileSnapshot {
            object_index: 42,
            object_generation: 1,
            skelmodel_id: 0,
            x: 71_617,
            y: 55_786,
            z: 622,
            vx: 28,
            vy: -8,
            vz: -4,
            facing: 0x2000,
            pitch: 0,
            roll: 0,
            proj_tag: FourCC(*b"wafm"),
            skmd_tag: Some(FourCC(*b"fids")),
            skan_tag: None,
            anim_index: None,
            frame_index: 0,
            frame_frac: 0.0,
            prev_anim: None,
            prev_frame: 0,
            blend_weight: 0.0,
            anim_clamped: false,
            skmd_part: 0,
            attached_skmd_parts: Default::default(),
            attached_skmds: Default::default(),
            team_index: None,
            unit_tag: None,
            team_colors: None,
            spri_tag: None,
            scale: 256,
            fade_counter: -1,
        };
        let p0 = interpolate_projectile_transform(&map.mesh.mesh, None, &proj, 0.0).pos;
        let pm = interpolate_projectile_transform(&map.mesh.mesh, None, &proj, 0.5).pos;
        let p1 = interpolate_projectile_transform(&map.mesh.mesh, None, &proj, 1.0).pos;

        let expected_p0 = m3_fixed_to_world(&map.mesh.mesh, 71_617 - 28, 55_786 + 8, 622 + 4);
        let expected_p1 = m3_fixed_to_world(&map.mesh.mesh, 71_617, 55_786, 622);
        for axis in 0..3 {
            assert!((p0[axis] - expected_p0[axis]).abs() < 1e-5);
            assert!((p1[axis] - expected_p1[axis]).abs() < 1e-5);
            assert!((pm[axis] - (expected_p0[axis] + expected_p1[axis]) * 0.5).abs() < 1e-5);
        }

        let mut stationary = proj.clone();
        stationary.vx = 0;
        stationary.vy = 0;
        stationary.vz = 0;
        let s0 = interpolate_projectile_transform(&map.mesh.mesh, None, &stationary, 0.0).pos;
        let s1 = interpolate_projectile_transform(&map.mesh.mesh, None, &stationary, 1.0).pos;
        for axis in 0..3 {
            assert!((s0[axis] - s1[axis]).abs() < 1e-5);
        }
    }

    #[test]
    fn load_skmd_gpu_keeps_textures_valid_after_temporary_cache_drop() {
        use mandrake_m3_render::{M3InstanceBuffer, M3InstancedBatch, M3ModelUniforms};
        use mandrake_tag::m3::{SkmdBone, SkmdPart, TxstFormat, TxstStack, TxstTag, TxstTexture};
        use mandrake_tag::tfl::gor::GorTagHeader;

        fn block_on<F: core::future::Future>(f: F) -> F::Output {
            let mut f = core::pin::pin!(f);
            let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
            loop {
                if let core::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                    return v;
                }
                std::thread::yield_now();
            }
        }

        let instance = wgpu::Instance::default();
        let Some(adapter) = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .ok()
        .or_else(|| {
            block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                force_fallback_adapter: true,
                ..Default::default()
            }))
            .ok()
        }) else {
            return;
        };
        let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: adapter.limits(),
            ..Default::default()
        })) else {
            return;
        };

        let txst_id = FourCC::new(*b"txsk");
        let skmd_id = FourCC::new(*b"skok");
        let txst_bytes = TxstTag {
            stacks: vec![TxstStack {
                flags: 0,
                textures: vec![TxstTexture {
                    format: TxstFormat::RawRgba32,
                    flags: 0,
                    width: 2,
                    height: 2,
                    metadata: [0; 3],
                    data: vec![
                        180, 120, 60, 255, 180, 120, 60, 255, 180, 120, 60, 255, 180, 120, 60, 255,
                    ],
                }],
            }],
        }
        .to_bytes()
        .expect("serialize txst");

        let bone_count = 1usize;
        let max_v = 3usize;
        let tri_cnt = 1usize;
        let qv_cnt = 4usize;
        let wref_cnt = max_v * 2;
        let uv_off = (SkmdPart::HEADER_SIZE + bone_count * SkmdBone::SIZE + 15) & !15;
        let lod_off = (uv_off + max_v * 8 + 15) & !15;
        let tris_off = lod_off + 0x24;
        let wpb_off = tris_off + tri_cnt * 6;
        let ec_off = wpb_off + bone_count * 2 - max_v * 2;
        let mvt_off = ec_off + max_v * 2;
        let wref_off = mvt_off + tri_cnt * 2;
        let vwc_off = wref_off + wref_cnt * 2;
        let qv_off = (vwc_off + max_v + 15) & !15;
        let part_len = qv_off + qv_cnt * 16;

        let mut part_raw = vec![0u8; part_len];
        part_raw[0..4].copy_from_slice(b"part");
        part_raw[0x20..0x24].copy_from_slice(&txst_id.0);
        part_raw[0x24..0x26].copy_from_slice(&(qv_cnt as u16).to_be_bytes());
        part_raw[0x26..0x28].copy_from_slice(&(max_v as u16).to_be_bytes());
        part_raw[0x28..0x2a].copy_from_slice(&(max_v as u16).to_be_bytes());
        part_raw[0x2a..0x2c].copy_from_slice(&1u16.to_be_bytes());
        part_raw[0x2c..0x2e].copy_from_slice(&(bone_count as u16).to_be_bytes());
        part_raw[0x34..0x38].copy_from_slice(&1.0f32.to_be_bytes());
        let bone_base = SkmdPart::HEADER_SIZE;
        part_raw[bone_base..bone_base + 4].copy_from_slice(b"root");
        part_raw[bone_base + 68..bone_base + 70].copy_from_slice(&(-1i16).to_be_bytes());
        part_raw[bone_base + 0x54..bone_base + 0x58].copy_from_slice(&1.0f32.to_be_bytes());
        part_raw[bone_base + 0x74..bone_base + 0x78].fill(0xff);
        let desc = SkmdPart::GROUP_TABLE_OFFSET;
        part_raw[desc..desc + 2].copy_from_slice(&(max_v as u16).to_be_bytes());
        part_raw[desc + 2..desc + 4].copy_from_slice(&(max_v as u16).to_be_bytes());
        part_raw[desc + 4..desc + 8].copy_from_slice(&(lod_off as u32).to_le_bytes());
        part_raw[desc + 8..desc + 12].copy_from_slice(&((part_len - lod_off) as u32).to_be_bytes());
        part_raw[lod_off..lod_off + 2].copy_from_slice(&(qv_cnt as u16).to_be_bytes());
        part_raw[lod_off + 4..lod_off + 6].copy_from_slice(&(tri_cnt as u16).to_be_bytes());
        part_raw[lod_off + 6..lod_off + 8].copy_from_slice(&(wref_cnt as u16).to_be_bytes());
        part_raw[tris_off..tris_off + 2].copy_from_slice(&0u16.to_be_bytes());
        part_raw[tris_off + 2..tris_off + 4].copy_from_slice(&1u16.to_be_bytes());
        part_raw[tris_off + 4..tris_off + 6].copy_from_slice(&2u16.to_be_bytes());
        part_raw[wpb_off..wpb_off + 2].copy_from_slice(&(qv_cnt as u16).to_be_bytes());
        for v in 0..max_v {
            part_raw[vwc_off + v] = 1;
            let base = wref_off + v * 4;
            part_raw[base..base + 2].copy_from_slice(&(v as u16).to_be_bytes());
            part_raw[base + 2..base + 4].copy_from_slice(&3u16.to_be_bytes());
        }
        for (i, qv) in [
            [0.0f32, 0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.0, 0.0, -1.0, 0.0],
        ]
        .iter()
        .enumerate()
        {
            let base = qv_off + i * 16;
            for (j, &val) in qv.iter().enumerate() {
                part_raw[base + j * 4..base + j * 4 + 4].copy_from_slice(&val.to_be_bytes());
            }
        }
        let mut skmd_bytes = vec![0u8; SkmdTag::HEADER_SIZE];
        skmd_bytes[0..4].fill(0xff);
        skmd_bytes[8..10].copy_from_slice(&1u16.to_be_bytes());
        let part_off = skmd_bytes.len();
        skmd_bytes[0x0c..0x10].copy_from_slice(&(part_off as u32).to_be_bytes());
        skmd_bytes[0x10..0x14].copy_from_slice(&(part_raw.len() as u32).to_be_bytes());
        skmd_bytes[0x14..0x18].copy_from_slice(&1u32.to_be_bytes());
        skmd_bytes.extend_from_slice(&part_raw);

        let make_hdr = |group: [u8; 4], id: FourCC, size: usize| GorTagHeader {
            name: id.as_str().into(),
            name_bytes: [0; 32],
            group: FourCC::new(group),
            id,
            reserved: 0,
            version: 1,
            unknown_2c: 0,
            flags: 0,
            offset: 0,
            size: size as u32,
            user_data: 0,
        };
        let archive = TagArchive::from_tfl_tags(
            "test",
            vec![
                (make_hdr(*b"txst", txst_id, txst_bytes.len()), txst_bytes),
                (make_hdr(*b"skmd", skmd_id, skmd_bytes.len()), skmd_bytes),
            ],
        );

        let config = mandrake_render::RenderPipelineConfig {
            width: 32,
            height: 32,
            target_format: wgpu::TextureFormat::Rgba8Unorm,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        };
        let terrain = mandrake_render::TerrainRenderer::new(&device, &queue, &config);
        let renderer =
            M3ModelRenderer::new(&device, &queue, &terrain.uniform_bind_group_layout, &config);
        let loaded = load_skmd_gpu(
            &archive, skmd_id, "idle", None, None, &device, &queue, &renderer,
        )
        .expect("load_skmd_gpu loads synthetic skmd");
        assert_eq!(loaded.parts.len(), 1);
        let pose = loaded
            .pose_cache
            .get(&SkmdPoseKey {
                part_idx: 0,
                anim_index: None,
                q_frame: 0,
            })
            .expect("initial pose uploaded");

        let mut inst_buf = M3InstanceBuffer::new(&device, 2, "Test load_skmd_gpu Instances");
        inst_buf.upload(
            &device,
            &queue,
            &[M3ModelUniforms::from_matrix([
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ])],
        );
        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Test load_skmd_gpu Color"),
            size: wgpu::Extent3d {
                width: 32,
                height: 32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Test load_skmd_gpu Depth"),
            size: wgpu::Extent3d {
                width: 32,
                height: 32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Test load_skmd_gpu Encoder"),
        });
        {
            let batches = [M3InstancedBatch {
                part: &loaded.parts[0].gpu,
                vertex_buffer: &pose.buffer,
                vertex_offset: 0,
                instances: 0..1,
            }];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Test load_skmd_gpu Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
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
            renderer.draw_instanced(
                &mut pass,
                &terrain.uniform_bind_group,
                inst_buf.buffer(),
                &batches,
            );
        }
        queue.submit([encoder.finish()]);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let err = block_on(scope.pop());
        assert!(
            err.is_none(),
            "load_skmd_gpu must keep bound textures alive after its temporary TxstBindGroupCache drops, got {err:?}"
        );
    }
}
