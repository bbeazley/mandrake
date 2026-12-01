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

use super::map::tag_data;
use super::textures::decode_txst_part_rgba;

pub(super) const MAX_CACHED_POSES_PER_SKMD: usize = 512;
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
    pub(super) buffers: Vec<wgpu::Buffer>,
    pub(super) all_bones: Vec<Vec<[[f32; 4]; 4]>>,
    pub(super) attach_bones: Vec<Vec<[[f32; 4]; 4]>>,
    pub(super) lpgr_bones: Vec<Vec<[[f32; 4]; 4]>>,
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
    pub(super) pose_cache: HashMap<(usize, usize), CachedSkmdPose>,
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
    pub(super) fn ensure_pose(
        &mut self,
        device: &wgpu::Device,
        renderer: &M3ModelRenderer,
        anim_index: usize,
        frame_index: usize,
        frame_id: u64,
    ) -> (usize, usize) {
        self.ensure_pose_with_mode(device, renderer, anim_index, frame_index, false, frame_id)
    }

    pub(super) fn ensure_pose_clamped(
        &mut self,
        device: &wgpu::Device,
        renderer: &M3ModelRenderer,
        anim_index: usize,
        frame_index: usize,
        frame_id: u64,
    ) -> (usize, usize) {
        self.ensure_pose_with_mode(device, renderer, anim_index, frame_index, true, frame_id)
    }

    pub(super) fn ensure_pose_with_mode(
        &mut self,
        device: &wgpu::Device,
        renderer: &M3ModelRenderer,
        anim_index: usize,
        frame_index: usize,
        clamp: bool,
        frame_id: u64,
    ) -> (usize, usize) {
        let key = if let Some(skan) = &self.skan {
            let count = skan_animation_frame_count(skan, anim_index);
            if count > 0 {
                let frame = if clamp {
                    frame_index.min(count - 1)
                } else {
                    frame_index % count
                };
                (anim_index, frame)
            } else {
                (0, 0)
            }
        } else {
            (0, 0)
        };
        if let Some(entry) = self.pose_cache.get_mut(&key) {
            entry.last_used_frame = frame_id;
            return key;
        }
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
        let mut buffers = Vec::with_capacity(self.parts.len());
        let mut all_bones = Vec::with_capacity(self.parts.len());
        let mut attach_bones = Vec::with_capacity(self.parts.len());
        let mut lpgr_bones = Vec::with_capacity(self.parts.len());
        for part in &self.parts {
            let (verts, bones) =
                part.prepared
                    .skin_frame_with_bones(self.skan.as_ref(), key.0, key.1);
            buffers.push(renderer.upload_vertices(device, &verts));
            let mats = part
                .skmd_attachments
                .iter()
                .filter_map(|&(bi, _)| bones.get(bi).copied())
                .collect();
            attach_bones.push(mats);
            let lpgr_mats = part
                .lpgr_attachments
                .iter()
                .filter_map(|&(bi, _)| bones.get(bi).copied())
                .collect();
            lpgr_bones.push(lpgr_mats);
            all_bones.push(bones);
        }
        self.pose_cache.insert(
            key,
            CachedSkmdPose {
                buffers,
                all_bones,
                attach_bones,
                lpgr_bones,
                last_used_frame: frame_id,
            },
        );
        key
    }
}

pub(super) struct PlacedModel {
    pub(super) skmd_idx: usize,
    pub(super) part_idx: usize,
    pub(super) world_pos: [f32; 3],
    pub(super) model_matrix: [[f32; 4]; 4],
    pub(super) anim_index: usize,
    pub(super) frame_offset: usize,
    pub(super) animated: bool,
    pub(super) primary_color: Option<[u8; 3]>,
    pub(super) secondary_color: Option<[u8; 3]>,
    pub(super) instance_bg: wgpu::BindGroup,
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
    let mut initial_buffers = Vec::new();
    let mut initial_all_bones = Vec::new();
    let mut initial_attach_bones = Vec::new();
    let mut initial_lpgr_bones = Vec::new();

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
        let mask = part
            .texture_stack
            .and_then(|id| decode_txst_material_mask(archive, id));
        let mask_ref = mask
            .as_ref()
            .map(|(mw, mh, mrgba)| (*mw, *mh, mrgba.as_slice()));
        let tex_bg = part
            .texture_stack
            .and_then(|id| decode_txst_part_rgba(archive, id, primary_color, secondary_color))
            .map(|(w, h, rgba)| {
                renderer.create_texture_bind_group_with_mask(device, queue, w, h, &rgba, mask_ref)
            })
            .unwrap_or_else(|| {
                renderer.create_texture_bind_group(device, queue, 1, 1, &[200, 200, 200, 255])
            });
        let gpu = renderer.upload_static_part(device, prepared.indices(), tex_bg);
        let vb = renderer.upload_vertices(device, &verts);
        let skan_bone_map = skan
            .as_ref()
            .map(|s| prepared.build_skan_bone_map(s))
            .unwrap_or_default();
        let sway_mesh = SkmdSwayMesh::from_part(part);
        parts.push(CachedSkmdPart {
            prepared,
            sway_mesh,
            skan_bone_map,
            gpu,
            weight: part.permutation_weight(),
            skmd_attachments,
            lpgr_attachments,
        });
        initial_buffers.push(vb);
        initial_all_bones.push(bones);
        initial_attach_bones.push(attach_mats);
        initial_lpgr_bones.push(lpgr_mats);
    }
    if parts.is_empty() && attachments.is_empty() {
        return None;
    }
    let mut pose_cache = HashMap::new();
    pose_cache.insert(
        (default_anim, 0),
        CachedSkmdPose {
            buffers: initial_buffers,
            all_bones: initial_all_bones,
            attach_bones: initial_attach_bones,
            lpgr_bones: initial_lpgr_bones,
            last_used_frame: 0,
        },
    );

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

pub(super) fn interpolate_projectile_transform(
    mesh: &mandrake_tag::mesh::MeshTag,
    prev: Option<&M3ProjectileSnapshot>,
    cur: &M3ProjectileSnapshot,
    alpha: f32,
) -> ([f32; 3], f32, [f32; 3]) {
    let (pos, smooth) = interpolate_fixed_pos(
        mesh,
        prev.map(|p| (p.x, p.y, p.z)),
        (cur.x, cur.y, cur.z),
        alpha,
    );
    let a = alpha.clamp(0.0, 1.0);
    if smooth && let Some(p) = prev {
        let yaw = lerp_facing_u16_rad(p.facing, cur.facing, a);
        let vel = [
            f32::from(p.vx) + (f32::from(cur.vx) - f32::from(p.vx)) * a,
            f32::from(p.vy) + (f32::from(cur.vy) - f32::from(p.vy)) * a,
            f32::from(p.vz) + (f32::from(cur.vz) - f32::from(p.vz)) * a,
        ];
        (pos, yaw, vel)
    } else {
        let yaw = (f32::from(cur.facing) / 65536.0) * std::f32::consts::TAU;
        let vel = [f32::from(cur.vx), f32::from(cur.vy), f32::from(cur.vz)];
        (pos, yaw, vel)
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
}
