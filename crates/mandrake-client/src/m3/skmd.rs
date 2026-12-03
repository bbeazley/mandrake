use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_m3_render::tree_sway::SkmdSwayMesh;
use mandrake_m3_render::{M3GpuStaticPart, M3ModelRenderer};
use mandrake_m3_sim::{M3MonsterSnapshot, M3ProjectileSnapshot};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{SkanTag, SkmdTag, TxstTag};
use mandrake_view::m3::{
    PreparedSkmdPart, SkanPoseBlend, resolve_skan_state_anim, skan_animation_frame_count,
};
use mandrake_view::model::ModelVertex;

use super::map::tag_data;
use super::textures::decode_txst_part_rgba;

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
    pub(super) prepared: PreparedSkmdPart,
    pub(super) sway_mesh: Option<SkmdSwayMesh>,
    pub(super) skan_bone_map: Vec<Option<usize>>,
    pub(super) gpu: M3GpuStaticPart,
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
    pub(super) skan: Option<SkanTag>,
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
                self.skan.as_ref(),
                SkanPoseBlend {
                    anim_index,
                    frame: key.q_frame as f32 / POSE_SUBFRAME_STEPS as f32,
                    clamp: false,
                    prev_anim: None,
                    blend_weight: 0.0,
                },
            ),
            None => (None, SkanPoseBlend::integer(0, 0, false)),
        };
        part.prepared.skin_pose_into(
            skan,
            skan.map(|_| part.skan_bone_map.as_slice()),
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

pub(super) const TXST_LAYER_TYPE_MASK: u16 = 0xff00;
pub(super) const TXST_LAYER_SELF_ILLUM: u16 = 0x0500;
pub(super) const TXST_LAYER_ENVMAP_GLOSS: u16 = 0x0600;

pub(super) fn decode_txst_material_mask(
    archive: &TagArchive,
    id: FourCC,
) -> Option<(u32, u32, Vec<u8>)> {
    let data = tag_data(archive, b"txst", id)?;
    let txst = TxstTag::from_bytes(&data).ok()?;
    let stack = txst.stacks.first()?;
    let glow_tex = stack
        .textures
        .iter()
        .find(|t| (t.flags & TXST_LAYER_TYPE_MASK) == TXST_LAYER_SELF_ILLUM);
    let gloss_tex = stack
        .textures
        .iter()
        .find(|t| (t.flags & TXST_LAYER_TYPE_MASK) == TXST_LAYER_ENVMAP_GLOSS);
    if glow_tex.is_none() && gloss_tex.is_none() {
        return None;
    }

    let glow = glow_tex.and_then(|t| {
        t.decode_luma()
            .ok()
            .map(|l| (u32::from(t.width), u32::from(t.height), l))
    });
    let gloss = gloss_tex.and_then(|t| {
        t.decode_luma()
            .ok()
            .map(|l| (u32::from(t.width), u32::from(t.height), l))
    });

    let (w, h) = match (&glow, &gloss) {
        (Some((gw, gh, _)), Some((sw, sh, _))) => ((*gw).max(*sw), (*gh).max(*sh)),
        (Some((gw, gh, _)), None) => (*gw, *gh),
        (None, Some((sw, sh, _))) => (*sw, *sh),
        (None, None) => return None,
    };
    if w == 0 || h == 0 {
        return None;
    }

    let sample = |layer: &Option<(u32, u32, Vec<u8>)>, x: u32, y: u32| -> u8 {
        let Some((lw, lh, data)) = layer else {
            return 0;
        };
        if *lw == 0 || *lh == 0 {
            return 0;
        }
        let sx = if *lw == w { x } else { (x * *lw) / w };
        let sy = if *lh == h { y } else { (y * *lh) / h };
        data.get((sy * *lw + sx) as usize).copied().unwrap_or(0)
    };

    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) as usize) * 4;
            rgba[idx] = sample(&glow, x, y);
            rgba[idx + 1] = sample(&gloss, x, y);
            rgba[idx + 2] = 0;
            rgba[idx + 3] = 255;
        }
    }
    Some((w, h, rgba))
}

pub(super) type TxstBindGroupKey = (FourCC, Option<[u8; 3]>, Option<[u8; 3]>);

#[derive(Default)]
pub(super) struct TxstBindGroupCache {
    txst_color_flags: HashMap<FourCC, (bool, bool)>,
    skmd_color_flags: HashMap<FourCC, (bool, bool)>,
    entries: HashMap<TxstBindGroupKey, Option<(wgpu::BindGroup, bool)>>,
    fallback: Option<(wgpu::BindGroup, bool)>,
}

impl TxstBindGroupCache {
    pub(super) fn txst_color_mask_flags(
        &mut self,
        archive: &TagArchive,
        id: FourCC,
    ) -> (bool, bool) {
        *self.txst_color_flags.entry(id).or_insert_with(|| {
            let Some(data) = tag_data(archive, b"txst", id) else {
                return (false, false);
            };
            let Ok(txst) = TxstTag::from_bytes(&data) else {
                return (false, false);
            };
            let Some(stack) = txst.stacks.first() else {
                return (false, false);
            };
            let has_primary = stack.textures.iter().any(|t| t.flags == 0x0300);
            let has_secondary = stack.textures.iter().any(|t| t.flags == 0x0301);
            (has_primary, has_secondary)
        })
    }

    pub(super) fn skmd_color_mask_flags(
        &mut self,
        archive: &TagArchive,
        skmd_id: FourCC,
    ) -> (bool, bool) {
        if let Some(&flags) = self.skmd_color_flags.get(&skmd_id) {
            return flags;
        }
        let mut has_primary = false;
        let mut has_secondary = false;
        if let Some(raw) = tag_data(archive, b"skmd", skmd_id)
            && let Ok(skmd) = SkmdTag::from_bytes(&raw)
        {
            for part in &skmd.parts {
                if let Some(txst_id) = part.texture_stack {
                    let (p, s) = self.txst_color_mask_flags(archive, txst_id);
                    has_primary |= p;
                    has_secondary |= s;
                    if has_primary && has_secondary {
                        break;
                    }
                }
            }
        }
        self.skmd_color_flags
            .insert(skmd_id, (has_primary, has_secondary));
        (has_primary, has_secondary)
    }

    pub(super) fn canonical_colors(
        &mut self,
        archive: &TagArchive,
        skmd_id: FourCC,
        primary_color: Option<[u8; 3]>,
        secondary_color: Option<[u8; 3]>,
    ) -> (Option<[u8; 3]>, Option<[u8; 3]>) {
        if primary_color.is_none() && secondary_color.is_none() {
            return (None, None);
        }
        let (has_p, has_s) = self.skmd_color_mask_flags(archive, skmd_id);
        (
            if has_p { primary_color } else { None },
            if has_s { secondary_color } else { None },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn get_or_load(
        &mut self,
        archive: &TagArchive,
        txst_id: Option<FourCC>,
        primary_color: Option<[u8; 3]>,
        secondary_color: Option<[u8; 3]>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &M3ModelRenderer,
    ) -> (wgpu::BindGroup, bool) {
        if let Some(id) = txst_id {
            let (has_p, has_s) = if primary_color.is_some() || secondary_color.is_some() {
                self.txst_color_mask_flags(archive, id)
            } else {
                (false, false)
            };
            let key = (
                id,
                if has_p { primary_color } else { None },
                if has_s { secondary_color } else { None },
            );
            if let Some(cached) = self.entries.get(&key) {
                if let Some((bg, alpha)) = cached {
                    return (bg.clone(), *alpha);
                }
            } else {
                let loaded =
                    decode_txst_part_rgba(archive, id, key.1, key.2).map(|(w, h, rgba)| {
                        let mask = decode_txst_material_mask(archive, id);
                        let mask_ref = mask
                            .as_ref()
                            .map(|(mw, mh, mrgba)| (*mw, *mh, mrgba.as_slice()));
                        renderer.create_texture_bind_group_with_mask_and_alpha(
                            device, queue, w, h, &rgba, mask_ref,
                        )
                    });
                let result = loaded.as_ref().map(|(bg, alpha)| (bg.clone(), *alpha));
                self.entries.insert(key, loaded);
                if let Some(pair) = result {
                    return pair;
                }
            }
        }
        self.fallback
            .get_or_insert_with(|| {
                renderer.create_texture_bind_group_with_mask_and_alpha(
                    device,
                    queue,
                    1,
                    1,
                    &[200, 200, 200, 255],
                    None,
                )
            })
            .clone()
    }
}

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
        .and_then(|d| SkanTag::from_bytes(&d).ok());

    let default_anim = skan
        .as_ref()
        .and_then(|s| resolve_skan_state_anim(s, preferred_state))
        .unwrap_or(0);
    let default_frame_count = skan
        .as_ref()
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
        let Some(prepared) = PreparedSkmdPart::from_part(part) else {
            continue;
        };
        let (verts, bones) = prepared.skin_frame_with_bones(skan.as_ref(), default_anim, 0);
        let attach_mats = skmd_attachments
            .iter()
            .filter_map(|&(bi, _)| bones.get(bi).copied())
            .collect();
        let lpgr_mats = lpgr_attachments
            .iter()
            .filter_map(|&(bi, _)| bones.get(bi).copied())
            .collect();
        let (tex_bg, alpha_tested) = txst_cache.get_or_load(
            archive,
            part.texture_stack,
            primary_color,
            secondary_color,
            device,
            queue,
            renderer,
        );
        let gpu = renderer.upload_static_part_with_alpha(
            device,
            prepared.indices(),
            tex_bg,
            alpha_tested,
        );
        let vb = renderer.upload_vertices(device, &verts);
        let skan_bone_map = skan
            .as_ref()
            .map(|s| prepared.build_skan_bone_map(s))
            .unwrap_or_default();
        let sway_mesh = SkmdSwayMesh::from_part(part);
        let part_idx = parts.len();
        parts.push(CachedSkmdPart {
            prepared,
            sway_mesh,
            skan_bone_map,
            gpu,
            weight: part.permutation_weight(),
            skmd_attachments,
            lpgr_attachments,
        });
        let init_anim = skan
            .as_ref()
            .filter(|s| skan_animation_frame_count(s, default_anim) > 0)
            .map(|_| default_anim);
        pose_cache.insert(
            SkmdPoseKey {
                part_idx,
                anim_index: init_anim,
                q_frame: 0,
            },
            CachedSkmdPose {
                buffer: vb,
                all_bones: bones,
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

pub(super) fn interpolate_projectile_transform(
    mesh: &mandrake_tag::mesh::MeshTag,
    prev: Option<&M3ProjectileSnapshot>,
    cur: &M3ProjectileSnapshot,
    alpha: f32,
) -> ProjectileTransform {
    let (pos, smooth) = interpolate_fixed_pos(
        mesh,
        prev.map(|p| (p.x, p.y, p.z)),
        (cur.x, cur.y, cur.z),
        alpha,
    );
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
    if a >= 0.9999 {
        return SkanPoseBlend {
            anim_index: usize::from(cur_anim),
            frame: cur_f,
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
        frame,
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
            attached_skmd_parts: Vec::new(),
            attached_skmds: Vec::new(),
            team_index: None,
            unit_tag: None,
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
}
