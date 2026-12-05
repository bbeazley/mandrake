use mandrake_common::FourCC;
use mandrake_m3_render::M3ModelUniforms;
use mandrake_m3_render::tree_sway::TreeSwayInstance;
use mandrake_m3_sim::M3ProjectileSnapshot;
use mandrake_render::PointLight;
use mandrake_view::m3::{m3_bone_matrix_yup, m3_mat4_mul};

use super::super::effects::{DynamicEffectOwner, LpgrChainInfo};
use super::super::skmd::SkmdPoseKey;

pub(in crate::m3) const BASE_MODEL_CULL_RADIUS: f32 = 40.0;
pub(in crate::m3) const TINY_PROJECTILE_SHADOW_MIN_RADIUS: f32 = 0.05;
pub(in crate::m3) const RESTING_DEBRIS_SHADOW_MIN_RADIUS: f32 = 0.75;

#[derive(Clone, Copy, Debug)]
pub(in crate::m3) struct Frustum {
    planes: [[f32; 4]; 6],
}

impl Frustum {
    pub(in crate::m3) fn from_view_proj(m: [[f32; 4]; 4]) -> Self {
        let row = |r: usize| [m[0][r], m[1][r], m[2][r], m[3][r]];
        let r0 = row(0);
        let r1 = row(1);
        let r2 = row(2);
        let r3 = row(3);
        let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
        let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
        let normalize = |p: [f32; 4]| {
            let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            if len > 1e-8 {
                let inv = 1.0 / len;
                [p[0] * inv, p[1] * inv, p[2] * inv, p[3] * inv]
            } else {
                [0.0, 0.0, 0.0, 1.0]
            }
        };
        // WebGPU/Vulkan clip depth is [0, 1], so the near plane is row2 rather than row3 + row2.
        Self {
            planes: [
                normalize(add(r3, r0)),
                normalize(sub(r3, r0)),
                normalize(add(r3, r1)),
                normalize(sub(r3, r1)),
                normalize(r2),
                normalize(sub(r3, r2)),
            ],
        }
    }

    #[inline]
    pub(in crate::m3) fn intersects_sphere(&self, center: [f32; 3], radius: f32) -> bool {
        let neg_r = -radius;
        for p in &self.planes {
            if p[0] * center[0] + p[1] * center[1] + p[2] * center[2] + p[3] < neg_r {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Copy, Debug)]
pub(in crate::m3) struct LocalBounds {
    pub(in crate::m3) center: [f32; 3],
    pub(in crate::m3) mesh_radius: f32,
    pub(in crate::m3) origin_radius: f32,
}

#[inline]
pub(super) fn transform_point_mat4(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

#[inline]
pub(super) fn mat4_max_scale(m: &[[f32; 4]; 4]) -> f32 {
    let sx = m[0][0] * m[0][0] + m[0][1] * m[0][1] + m[0][2] * m[0][2];
    let sy = m[1][0] * m[1][0] + m[1][1] * m[1][1] + m[1][2] * m[1][2];
    let sz = m[2][0] * m[2][0] + m[2][1] * m[2][1] + m[2][2] * m[2][2];
    sx.max(sy).max(sz).sqrt()
}

#[inline]
pub(in crate::m3) fn projectile_casts_shadow(
    p: &M3ProjectileSnapshot,
    world_mesh_radius: f32,
    fade_alpha: f32,
) -> bool {
    if fade_alpha < 0.999 || world_mesh_radius < TINY_PROJECTILE_SHADOW_MIN_RADIUS {
        return false;
    }
    let resting = p.vx == 0 && p.vy == 0 && p.vz == 0;
    !(resting && world_mesh_radius < RESTING_DEBRIS_SHADOW_MIN_RADIUS)
}

pub(in crate::m3) type UnitTeamColors = (Option<[u8; 3]>, Option<[u8; 3]>);

pub(in crate::m3) const POSE_BLEND_STEPS: u8 = 8;
pub(in crate::m3) const MAX_BLENDED_POSE_CACHE: usize = 256;
pub(in crate::m3) const BLENDED_POSE_STALE_FRAMES: u64 = 16;
pub(in crate::m3) const TREE_SWAY_BONE_EPS: f32 = 5e-4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::m3) struct BlendedPoseKey {
    pub(in crate::m3) skmd_idx: usize,
    pub(in crate::m3) part_idx: usize,
    pub(in crate::m3) anim_index: usize,
    pub(in crate::m3) q_frame: u32,
    pub(in crate::m3) prev_anim: usize,
    pub(in crate::m3) prev_frame: usize,
    pub(in crate::m3) q_blend: u8,
}

pub(in crate::m3) struct CachedBlendedPose {
    pub(in crate::m3) verts: Vec<mandrake_view::model::ModelVertex>,
    pub(in crate::m3) bones: Vec<[[f32; 4]; 4]>,
    pub(in crate::m3) last_used_frame: u64,
    pub(in crate::m3) version: u64,
}

pub(in crate::m3) struct CachedTreeSway {
    pub(in crate::m3) skmd_idx: usize,
    pub(in crate::m3) part_idx: usize,
    pub(in crate::m3) x: i32,
    pub(in crate::m3) y: i32,
    pub(in crate::m3) z: i32,
    pub(in crate::m3) facing: u16,
    pub(in crate::m3) instance: TreeSwayInstance,
    pub(in crate::m3) cached_verts: Vec<mandrake_view::model::ModelVertex>,
    pub(in crate::m3) cached_bones: Vec<[[f32; 4]; 4]>,
    pub(in crate::m3) cached_tick: Option<u32>,
    pub(in crate::m3) cached_q_alpha: u8,
    pub(in crate::m3) version: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::m3) enum DynamicArenaEntryId {
    SwayTree { object_index: usize, version: u64 },
    BlendedPose { key: BlendedPoseKey, version: u64 },
    Ragdoll { version: u64 },
}

pub(in crate::m3) fn bones_within_eps(a: &[[[f32; 4]; 4]], b: &[[[f32; 4]; 4]], eps: f32) -> bool {
    if a.len() != b.len() {
        return false;
    }
    for (ma, mb) in a.iter().zip(b.iter()) {
        for col in 0..4 {
            for row in 0..4 {
                if (ma[col][row] - mb[col][row]).abs() > eps {
                    return false;
                }
            }
        }
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::m3) enum PoseBufferRef {
    Cached(SkmdPoseKey),
    DynamicArena(u64),
}

#[derive(Clone, Copy)]
pub(in crate::m3) struct VisibleModelEntry {
    pub(in crate::m3) skmd_idx: usize,
    pub(in crate::m3) part_idx: usize,
    pub(in crate::m3) pose_ref: PoseBufferRef,
    pub(in crate::m3) alpha_tested: bool,
    pub(in crate::m3) uniforms: M3ModelUniforms,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::m3) struct InstancedBatchSpec {
    pub(in crate::m3) skmd_idx: usize,
    pub(in crate::m3) part_idx: usize,
    pub(in crate::m3) pose_ref: PoseBufferRef,
    pub(in crate::m3) start: u32,
    pub(in crate::m3) end: u32,
}

#[derive(Clone, Copy)]
pub(in crate::m3) struct CachedSceneryTransform {
    pub(in crate::m3) object_index: usize,
    pub(in crate::m3) x: i32,
    pub(in crate::m3) y: i32,
    pub(in crate::m3) z: i32,
    pub(in crate::m3) facing: u16,
    pub(in crate::m3) pitch: i16,
    pub(in crate::m3) roll: i16,
    pub(in crate::m3) scale: i16,
    pub(in crate::m3) skmd_tag: FourCC,
    pub(in crate::m3) skmd_part: i16,
    pub(in crate::m3) sway: bool,
    pub(in crate::m3) animated_or_attached: bool,
    pub(in crate::m3) skmd_idx: usize,
    pub(in crate::m3) part_idx: usize,
    pub(in crate::m3) alpha_tested: bool,
    pub(in crate::m3) has_lpgr_attachments: bool,
    pub(in crate::m3) world_pos: [f32; 3],
    pub(in crate::m3) bound_center: [f32; 3],
    pub(in crate::m3) bound_radius: f32,
    pub(in crate::m3) uniforms: M3ModelUniforms,
}

#[derive(Clone, Copy)]
pub(in crate::m3) struct CachedProjectileTransform {
    pub(in crate::m3) object_generation: u32,
    pub(in crate::m3) x: i32,
    pub(in crate::m3) y: i32,
    pub(in crate::m3) z: i32,
    pub(in crate::m3) facing: u16,
    pub(in crate::m3) pitch: i16,
    pub(in crate::m3) roll: i16,
    pub(in crate::m3) scale: i16,
    pub(in crate::m3) skmd_tag: FourCC,
    pub(in crate::m3) skmd_part: u16,
    pub(in crate::m3) unit_tag: Option<FourCC>,
    pub(in crate::m3) skelmodel_id: u64,
    pub(in crate::m3) stable_tick: u32,
    pub(in crate::m3) skmd_idx: usize,
    pub(in crate::m3) part_idx: usize,
    pub(in crate::m3) alpha_tested: bool,
    pub(in crate::m3) has_lpgr_attachments: bool,
    pub(in crate::m3) has_skmd_attachments: bool,
    pub(in crate::m3) world_pos: [f32; 3],
    pub(in crate::m3) yaw: f32,
    pub(in crate::m3) pitch_rad: f32,
    pub(in crate::m3) roll_rad: f32,
    pub(in crate::m3) scale_f: f32,
    pub(in crate::m3) bound_radius: f32,
    pub(in crate::m3) casts_shadow: bool,
    pub(in crate::m3) uniforms: M3ModelUniforms,
    pub(in crate::m3) primary_color: Option<[u8; 3]>,
    pub(in crate::m3) secondary_color: Option<[u8; 3]>,
}

pub(in crate::m3) fn pack_instanced_batches(
    entries: &mut [VisibleModelEntry],
    sort_opaque: bool,
    uniforms_out: &mut Vec<M3ModelUniforms>,
    batches_out: &mut Vec<InstancedBatchSpec>,
) {
    if sort_opaque {
        entries.sort_by_key(|e| (e.alpha_tested, e.skmd_idx, e.part_idx, e.pose_ref));
    }
    for entry in entries.iter() {
        let idx = uniforms_out.len() as u32;
        uniforms_out.push(entry.uniforms);
        if let Some(last) = batches_out.last_mut()
            && last.skmd_idx == entry.skmd_idx
            && last.part_idx == entry.part_idx
            && last.pose_ref == entry.pose_ref
            && last.end == idx
        {
            last.end = idx + 1;
        } else {
            batches_out.push(InstancedBatchSpec {
                skmd_idx: entry.skmd_idx,
                part_idx: entry.part_idx,
                pose_ref: entry.pose_ref,
                start: idx,
                end: idx + 1,
            });
        }
    }
}
pub(in crate::m3) type StaticAttachmentEntry = (
    usize,
    usize,
    SkmdPoseKey,
    [[f32; 4]; 4],
    Option<[u8; 3]>,
    Option<[u8; 3]>,
    usize,
    bool,
    bool,
);
pub(in crate::m3) type LpgrLightEntry = (
    (DynamicEffectOwner, FourCC, usize),
    [f32; 3],
    f32,
    f32,
    std::sync::Arc<LpgrChainInfo>,
);
pub(in crate::m3) type DetachedLightEntry = ([f32; 3], f32, f32, FourCC, f32);

pub(in crate::m3) fn flicker_multiplier(t_sec: f32, phase: f32) -> f32 {
    0.92 + 0.08 * (t_sec * 11.0 + phase * 2.7).sin() + 0.05 * (t_sec * 19.0 + phase * 5.3).cos()
}

pub(in crate::m3) fn light_sort_key(pl: &PointLight, cam_target: [f32; 3]) -> f32 {
    ((pl.pos[0] - cam_target[0]).powi(2) + (pl.pos[2] - cam_target[2]).powi(2)).sqrt() - pl.pos[3]
}

pub(in crate::m3) use mandrake_m3_render::load_m3_mesh_envmap_rgba;

pub(super) fn attached_child_world_matrices(
    parent_world: [[f32; 4]; 4],
    parent_lpgr_world: [[f32; 4]; 4],
    bone_zup: [[f32; 4]; 4],
    parent_scale: f32,
    child_scale: f32,
) -> ([[f32; 4]; 4], [[f32; 4]; 4]) {
    // Attached skmd meshes inherit the parent's part scale instead of their own part.scale.
    let rel_scale = if child_scale > 1e-6 {
        parent_scale / child_scale
    } else {
        parent_scale
    };
    let mesh_bone_yup = m3_bone_matrix_yup(bone_zup, parent_scale, rel_scale);
    let child_world = m3_mat4_mul(parent_world, mesh_bone_yup);
    // Particle emitters evaluate attached bones in the child's own part.scale under the
    // parent bone's unscaled rotation, so they do not inherit the mesh rel_scale ratio.
    let lpgr_bone_yup = m3_bone_matrix_yup(bone_zup, parent_scale, 1.0);
    let child_lpgr_world = m3_mat4_mul(parent_lpgr_world, lpgr_bone_yup);
    (child_world, child_lpgr_world)
}

#[derive(Clone, Copy)]
pub(in crate::m3) struct UnitSelectionExtra {
    pub(super) mana_fraction: Option<f32>,
    pub(super) floats: bool,
    pub(super) alive: bool,
    pub(super) skmd_tag: Option<FourCC>,
    pub(super) skmd_part: u16,
}

pub(super) fn parse_skmd_selection_bounds(data: &[u8]) -> Vec<(f32, f32)> {
    if data.len() < mandrake_tag::m3::SkmdTag::HEADER_SIZE {
        return Vec::new();
    }
    let part_count = u16::from_be_bytes([data[8], data[9]]) as usize;
    if part_count > mandrake_tag::m3::SkmdTag::MAX_PARTS {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(part_count);
    for i in 0..part_count {
        let desc = 0x0c + i * 16;
        let offset =
            u32::from_be_bytes([data[desc], data[desc + 1], data[desc + 2], data[desc + 3]])
                as usize;
        let size = u32::from_be_bytes([
            data[desc + 4],
            data[desc + 5],
            data[desc + 6],
            data[desc + 7],
        ]) as usize;
        let Some(part) = offset
            .checked_add(size)
            .and_then(|end| data.get(offset..end))
        else {
            return Vec::new();
        };
        if part.len() < 0x5c {
            out.push((0.0, 0.0));
            continue;
        }
        let sel_r = i32::from_be_bytes([part[0x50], part[0x51], part[0x52], part[0x53]]);
        let sel_min_z = i32::from_be_bytes([part[0x54], part[0x55], part[0x56], part[0x57]]);
        let sel_max_z = i32::from_be_bytes([part[0x58], part[0x59], part[0x5a], part[0x5b]]);
        let radius_cells = (sel_r as f32 / 512.0).max(0.0);
        let height_cells = ((sel_max_z - sel_min_z) as f32 / 512.0).max(0.0);
        out.push((radius_cells, height_cells));
    }
    out
}
