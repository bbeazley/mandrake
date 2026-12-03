use mandrake_tag::m3::{SkanTag, SkmdBone, SkmdPart};

use crate::model::ModelVertex;

use super::math::{
    MAT4_IDENTITY, Mat4Cols, mat4_from_unit_quat_translation, mat4_mul, mat4_mul_vec4,
    quat_normalize, quat_slerp, vec3_lerp, vec3_normalize,
};

pub(super) fn be_u16(data: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(bytes))
}

pub(super) fn be_i16(data: &[u8], off: usize) -> Option<i16> {
    let bytes: [u8; 2] = data.get(off..off + 2)?.try_into().ok()?;
    Some(i16::from_be_bytes(bytes))
}

fn le_u32(data: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn be_f32(data: &[u8], off: usize) -> Option<f32> {
    let bytes: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
    Some(f32::from_be_bytes(bytes))
}

fn compute_skmd_bind_world(bind_local: &[Mat4Cols], bone_parents: &[i16]) -> Vec<Mat4Cols> {
    let mut world = vec![MAT4_IDENTITY; bind_local.len()];
    for (i, (&local, &parent)) in bind_local.iter().zip(bone_parents).enumerate() {
        world[i] = if parent >= 0 && (parent as usize) < i {
            mat4_mul(world[parent as usize], local)
        } else {
            local
        };
    }
    world
}

pub fn resolve_skan_state_anim(skan: &SkanTag, preferred_state: &str) -> Option<usize> {
    if skan.animations.is_empty() {
        return None;
    }
    let idx = skan
        .states
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(preferred_state))
        .and_then(|s| s.anims.iter().max_by_key(|a| a.weight))
        .map(|a| usize::from(a.anim_index))
        .filter(|&i| i < skan.animations.len())
        .unwrap_or(0);
    Some(idx)
}

pub fn skan_animation_frame_count(skan: &SkanTag, anim_index: usize) -> usize {
    skan.animations
        .get(anim_index)
        .map_or(0, |a| a.frames.len())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkanPoseBlend {
    pub anim_index: usize,
    pub frame: f32,
    pub clamp: bool,
    pub prev_anim: Option<(usize, usize)>,
    pub blend_weight: f32,
}

impl SkanPoseBlend {
    pub fn integer(anim_index: usize, frame_index: usize, clamp: bool) -> Self {
        Self {
            anim_index,
            frame: frame_index as f32,
            clamp,
            prev_anim: None,
            blend_weight: 0.0,
        }
    }
}

fn sample_skan_bone_frame(
    anim: &mandrake_tag::m3::SkanAnimation,
    frame_idx: usize,
    bone_idx: usize,
    pos_scale: f32,
    bind_rot: [f32; 4],
    bind_pos: [f32; 3],
) -> ([f32; 4], [f32; 3]) {
    if let Some(pose) = anim
        .frames
        .get(frame_idx)
        .and_then(|f| f.bones.get(bone_idx))
    {
        let p = [
            f32::from(pose.position[0]) * pos_scale,
            f32::from(pose.position[1]) * pos_scale,
            f32::from(pose.position[2]) * pos_scale,
        ];
        let q = quat_normalize([
            f32::from(pose.rotation[0]) / 32767.0,
            f32::from(pose.rotation[1]) / 32767.0,
            f32::from(pose.rotation[2]) / 32767.0,
            f32::from(pose.rotation[3]) / 32767.0,
        ]);
        (q, p)
    } else {
        (quat_normalize(bind_rot), bind_pos)
    }
}

pub fn evaluate_skan_world_bones_blended_into(
    skan: &SkanTag,
    pose: SkanPoseBlend,
    out_world: &mut Vec<Mat4Cols>,
) {
    let bone_count = skan.bones.len();
    out_world.clear();
    if bone_count == 0 {
        return;
    }
    out_world.resize(bone_count, MAT4_IDENTITY);

    let anim = skan
        .animations
        .get(pose.anim_index)
        .or_else(|| skan.animations.first());
    let pos_scale = anim.map_or(1.0 / 128.0, |a| a.position_scale());
    let (f0, f1, frac) = if let Some(a) = anim {
        let fc = a.frames.len();
        if fc <= 1 {
            (0usize, 0usize, 0.0f32)
        } else if pose.clamp {
            let f = pose.frame.clamp(0.0, (fc - 1) as f32);
            let i0 = (f.floor() as usize).min(fc - 1);
            let i1 = (i0 + 1).min(fc - 1);
            (i0, i1, (f - f.floor()).clamp(0.0, 1.0))
        } else {
            let f = pose.frame.rem_euclid(fc as f32);
            let i0 = (f.floor() as usize) % fc;
            let i1 = (i0 + 1) % fc;
            (i0, i1, (f - f.floor()).clamp(0.0, 1.0))
        }
    } else {
        (0, 0, 0.0)
    };

    let blend_w = pose.blend_weight.clamp(0.0, 1.0);
    let prev_sample = if blend_w > 1e-4 {
        pose.prev_anim.and_then(|(pa_idx, pf_idx)| {
            let pa = skan.animations.get(pa_idx)?;
            if pa.frames.is_empty() {
                return None;
            }
            Some((pa, pf_idx.min(pa.frames.len() - 1), pa.position_scale()))
        })
    } else {
        None
    };

    for (i, bone) in skan.bones.iter().enumerate() {
        let (mut rot, mut pos) = if let Some(a) = anim
            && !a.frames.is_empty()
        {
            let (q0, p0) =
                sample_skan_bone_frame(a, f0, i, pos_scale, bone.bind_rotation, bone.bind_position);
            if frac > 1e-5 && f0 != f1 {
                let (q1, p1) = sample_skan_bone_frame(
                    a,
                    f1,
                    i,
                    pos_scale,
                    bone.bind_rotation,
                    bone.bind_position,
                );
                (quat_slerp(q0, q1, frac), vec3_lerp(p0, p1, frac))
            } else {
                (q0, p0)
            }
        } else {
            (quat_normalize(bone.bind_rotation), bone.bind_position)
        };

        if let Some((pa, pf_idx, prev_scale)) = prev_sample {
            let (pq, pp) = sample_skan_bone_frame(
                pa,
                pf_idx,
                i,
                prev_scale,
                bone.bind_rotation,
                bone.bind_position,
            );
            rot = quat_slerp(rot, pq, blend_w);
            pos = vec3_lerp(pos, pp, blend_w);
        }

        let local = mat4_from_unit_quat_translation(rot, pos);
        out_world[i] = if bone.parent_index >= 0 && (bone.parent_index as usize) < i {
            mat4_mul(out_world[bone.parent_index as usize], local)
        } else {
            local
        };
    }
}

pub fn evaluate_skan_world_bones_by_anim(
    skan: &SkanTag,
    anim_index: usize,
    frame_index: usize,
) -> Vec<(String, Mat4Cols)> {
    let mut world = Vec::with_capacity(skan.bones.len());
    evaluate_skan_world_bones_blended_into(
        skan,
        SkanPoseBlend::integer(anim_index, frame_index, false),
        &mut world,
    );
    skan.bones
        .iter()
        .zip(world)
        .map(|(b, m)| (b.name.clone(), m))
        .collect()
}

pub fn evaluate_skan_world_bones(
    skan: &SkanTag,
    preferred_state: &str,
    frame_index: usize,
) -> Vec<(String, Mat4Cols)> {
    let anim_idx = resolve_skan_state_anim(skan, preferred_state).unwrap_or(0);
    evaluate_skan_world_bones_by_anim(skan, anim_idx, frame_index)
}

#[derive(Clone, Debug)]
struct PreparedBoneQv {
    bone_index: usize,
    qv_start: usize,
    count: usize,
}

#[derive(Clone, Debug)]
pub struct PreparedSkmdPart {
    bone_names: Vec<String>,
    bone_parents: Vec<i16>,
    bind_local: Vec<Mat4Cols>,
    bind_world: Vec<Mat4Cols>,
    bone_qvs: Vec<PreparedBoneQv>,
    quadverts: Vec<[f32; 4]>,
    wrefs: Vec<u16>,
    vwc: Vec<u8>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    scale: f32,
}

impl PreparedSkmdPart {
    pub fn from_part(part: &SkmdPart) -> Option<Self> {
        let data = &part.raw_data;
        let bone_count = usize::from(part.bone_count);
        let max_v = usize::from(part.vertex_count);
        let lod_count = usize::from(part.group_count);
        if bone_count == 0
            || max_v == 0
            || lod_count == 0
            || lod_count > SkmdPart::MAX_GROUPS
            || part.bones.len() != bone_count
        {
            return None;
        }

        let bone_parents: Vec<i16> = part.bones.iter().map(|b| b.parent_index).collect();
        let bind_local: Vec<Mat4Cols> = part
            .bones
            .iter()
            .map(|b| {
                mat4_from_unit_quat_translation(quat_normalize(b.bind_rotation), b.bind_position)
            })
            .collect();
        let bind_world = compute_skmd_bind_world(&bind_local, &bone_parents);
        let bone_names: Vec<String> = part.bones.iter().map(|b| b.name.clone()).collect();

        let uv_off = SkmdPart::HEADER_SIZE
            .checked_add(bone_count.checked_mul(SkmdBone::SIZE)?)?
            .checked_add(15)?
            & !15;
        if uv_off.checked_add(max_v.checked_mul(8)?)? > data.len() {
            return None;
        }
        let mut uvs = Vec::with_capacity(max_v);
        for v in 0..max_v {
            uvs.push([
                be_f32(data, uv_off + v * 8)?,
                be_f32(data, uv_off + v * 8 + 4)?,
            ]);
        }

        let lod_idx = lod_count - 1;
        let desc_base = SkmdPart::GROUP_TABLE_OFFSET.checked_add(lod_idx.checked_mul(16)?)?;
        let lod_max_v = usize::from(be_u16(data, desc_base)?);
        let lod_min_v = usize::from(be_u16(data, desc_base + 2)?);
        let lod_off = le_u32(data, desc_base + 4)? as usize;
        let tris_off = lod_off.checked_add(0x24)?;
        if tris_off > data.len() || lod_min_v == 0 || lod_max_v > max_v || lod_min_v > max_v {
            return None;
        }

        let qv_cnt = usize::from(be_u16(data, lod_off)?);
        let tri_cnt = usize::from(be_u16(data, lod_off + 4)?);
        let wref_cnt = usize::from(be_u16(data, lod_off + 6)?);
        if tri_cnt == 0 || qv_cnt == 0 {
            return None;
        }

        let wpb_off = tris_off.checked_add(tri_cnt.checked_mul(6)?)?;
        let ec_off = wpb_off
            .checked_add(bone_count.checked_mul(2)?)?
            .checked_sub(lod_max_v.checked_mul(2)?)?;
        let mvt_off = ec_off.checked_add(lod_min_v.checked_mul(2)?)?;
        let wref_off = mvt_off.checked_add(tri_cnt.checked_mul(2)?)?;
        let vwc_off = wref_off.checked_add(wref_cnt.checked_mul(2)?)?;
        let qv_off = vwc_off.checked_add(lod_min_v)?.checked_add(15)? & !15;
        if qv_off.checked_add(qv_cnt.checked_mul(16)?)? > data.len() {
            return None;
        }

        let mut quadverts = Vec::with_capacity(qv_cnt);
        for qi in 0..qv_cnt {
            let base = qv_off + qi * 16;
            quadverts.push([
                be_f32(data, base)?,
                be_f32(data, base + 4)?,
                be_f32(data, base + 8)?,
                be_f32(data, base + 12)?,
            ]);
        }

        let mut bone_qvs = Vec::with_capacity(bone_count);
        let mut cursor = 0usize;
        for b in 0..bone_count {
            let count = usize::from(be_u16(data, wpb_off + b * 2)?);
            let padded = count.checked_add(3)? & !3;
            let clamped = count.min(qv_cnt.saturating_sub(cursor));
            if clamped > 0 {
                bone_qvs.push(PreparedBoneQv {
                    bone_index: b,
                    qv_start: cursor,
                    count: clamped,
                });
            }
            cursor = cursor.saturating_add(padded);
        }

        let mut vwc = Vec::with_capacity(lod_min_v);
        for v in 0..lod_min_v {
            vwc.push(*data.get(vwc_off + v)?);
        }

        let mut wrefs = Vec::with_capacity(wref_cnt);
        for w in 0..wref_cnt {
            wrefs.push(be_u16(data, wref_off + w * 2)?);
        }

        let total_wrefs = vwc.iter().try_fold(0usize, |acc, &n| {
            acc.checked_add(usize::from(n).checked_mul(2)?)
        })?;
        if total_wrefs > wrefs.len()
            || wrefs[..total_wrefs]
                .iter()
                .any(|&idx| usize::from(idx) >= quadverts.len())
        {
            return None;
        }
        uvs.truncate(lod_min_v);

        let mut indices = Vec::with_capacity(tri_cnt.checked_mul(3)?);
        for t in 0..tri_cnt {
            let i0 = u32::from(be_u16(data, tris_off + t * 6)?);
            let i1 = u32::from(be_u16(data, tris_off + t * 6 + 2)?);
            let i2 = u32::from(be_u16(data, tris_off + t * 6 + 4)?);
            if (i0 as usize) < lod_min_v && (i1 as usize) < lod_min_v && (i2 as usize) < lod_min_v {
                indices.push(i0);
                indices.push(i1);
                indices.push(i2);
            }
        }
        if indices.is_empty() {
            return None;
        }

        let scale = if part.scale.is_finite() && part.scale > 0.0 {
            part.scale
        } else {
            1.0
        };

        Some(Self {
            bone_names,
            bone_parents,
            bind_local,
            bind_world,
            bone_qvs,
            quadverts,
            wrefs,
            vwc,
            uvs,
            indices,
            scale,
        })
    }

    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    pub fn vertex_count(&self) -> usize {
        self.vwc.len()
    }

    pub fn part_scale(&self) -> f32 {
        self.scale
    }

    pub fn bone_names(&self) -> &[String] {
        &self.bone_names
    }

    pub fn bone_parents(&self) -> &[i16] {
        &self.bone_parents
    }

    pub fn bind_local(&self) -> &[Mat4Cols] {
        &self.bind_local
    }

    pub fn bind_world(&self) -> &[Mat4Cols] {
        &self.bind_world
    }

    pub fn build_skan_bone_map(&self, skan: &SkanTag) -> Vec<Option<usize>> {
        let mut map = Vec::with_capacity(self.bone_names.len());
        let mut any_name_match = false;
        for name in &self.bone_names {
            let found = skan.bones.iter().position(|b| b.name == *name);
            if found.is_some() {
                any_name_match = true;
            }
            map.push(found);
        }
        if !any_name_match && self.bone_names.len() == skan.bones.len() {
            for (i, slot) in map.iter_mut().enumerate() {
                *slot = Some(i);
            }
        }
        map
    }

    pub fn evaluate_bones_zup_blended_into(
        &self,
        skan: Option<&SkanTag>,
        bone_map: Option<&[Option<usize>]>,
        pose: SkanPoseBlend,
        scratch_skan_world: &mut Vec<Mat4Cols>,
        out_bones: &mut Vec<Mat4Cols>,
    ) {
        out_bones.clear();
        let Some(skan) = skan else {
            out_bones.extend_from_slice(&self.bind_world);
            return;
        };
        evaluate_skan_world_bones_blended_into(skan, pose, scratch_skan_world);
        out_bones.resize(self.bone_names.len(), MAT4_IDENTITY);

        if let Some(map) = bone_map
            && map.len() == self.bone_names.len()
        {
            for (i, &mapped) in map.iter().enumerate() {
                if let Some(si) = mapped
                    && let Some(&m) = scratch_skan_world.get(si)
                {
                    out_bones[i] = m;
                } else {
                    let parent = self.bone_parents[i];
                    out_bones[i] = if parent >= 0 && (parent as usize) < i {
                        mat4_mul(out_bones[parent as usize], self.bind_local[i])
                    } else {
                        self.bind_world[i]
                    };
                }
            }
            return;
        }

        let mut any_name_match = false;
        for (i, name) in self.bone_names.iter().enumerate() {
            if let Some(si) = skan.bones.iter().position(|b| b.name == *name)
                && let Some(&m) = scratch_skan_world.get(si)
            {
                any_name_match = true;
                out_bones[i] = m;
            } else {
                // Preserve attachment/weapon bones absent from skan relative to their animated parent.
                let parent = self.bone_parents[i];
                out_bones[i] = if parent >= 0 && (parent as usize) < i {
                    mat4_mul(out_bones[parent as usize], self.bind_local[i])
                } else {
                    self.bind_world[i]
                };
            }
        }
        if !any_name_match && self.bone_names.len() == scratch_skan_world.len() {
            out_bones.copy_from_slice(scratch_skan_world);
        }
    }

    pub fn evaluate_bones_zup(
        &self,
        skan: Option<&SkanTag>,
        anim_index: usize,
        frame_index: usize,
    ) -> Vec<Mat4Cols> {
        let mut scratch = Vec::new();
        let mut world = Vec::with_capacity(self.bone_names.len());
        self.evaluate_bones_zup_blended_into(
            skan,
            None,
            SkanPoseBlend::integer(anim_index, frame_index, false),
            &mut scratch,
            &mut world,
        );
        world
    }

    pub fn skin_from_bones_zup_into(
        &self,
        bones_zup: &[Mat4Cols],
        out_verts: &mut Vec<ModelVertex>,
        scratch_qv: &mut Vec<[f32; 4]>,
    ) {
        scratch_qv.clear();
        scratch_qv.resize(self.quadverts.len(), [0.0f32; 4]);
        for bq in &self.bone_qvs {
            let m = bones_zup
                .get(bq.bone_index)
                .copied()
                .unwrap_or(self.bind_world[bq.bone_index]);
            for qi in bq.qv_start..bq.qv_start + bq.count {
                scratch_qv[qi] = mat4_mul_vec4(m, self.quadverts[qi]);
            }
        }

        out_verts.clear();
        out_verts.reserve(self.vwc.len());
        let qv = &scratch_qv[..self.quadverts.len()];
        let mut wref_cursor = 0usize;
        for (v, &n_weights) in self.vwc.iter().enumerate() {
            let n_w = usize::from(n_weights);
            let mut pos_sum = [0.0f32; 3];
            let mut norm_sum = [0.0f32; 3];
            // Weight references are grouped per vertex: all position indices, then all normal indices.
            for &p_idx in &self.wrefs[wref_cursor..wref_cursor + n_w] {
                let p = qv[usize::from(p_idx)];
                pos_sum[0] += p[0];
                pos_sum[1] += p[1];
                pos_sum[2] += p[2];
            }
            wref_cursor += n_w;
            for &n_idx in &self.wrefs[wref_cursor..wref_cursor + n_w] {
                let n = qv[usize::from(n_idx)];
                norm_sum[0] += n[0];
                norm_sum[1] += n[1];
                norm_sum[2] += n[2];
            }
            wref_cursor += n_w;
            let n_unit = vec3_normalize(norm_sum);
            // Convert Myth III Z-up right-handed coordinates into Mandrake Y-up coordinates.
            let pos = [
                pos_sum[0] * self.scale,
                pos_sum[2] * self.scale,
                -pos_sum[1] * self.scale,
            ];
            // Myth III skmd stores inward-pointing vertex normals; negate to outward-pointing Y-up.
            let normal = [-n_unit[0], -n_unit[2], n_unit[1]];
            out_verts.push(ModelVertex::new(pos, normal, self.uvs[v]));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn skin_pose_into(
        &self,
        skan: Option<&SkanTag>,
        bone_map: Option<&[Option<usize>]>,
        pose: SkanPoseBlend,
        out_verts: &mut Vec<ModelVertex>,
        out_bones: &mut Vec<Mat4Cols>,
        scratch_skan_world: &mut Vec<Mat4Cols>,
        scratch_qv: &mut Vec<[f32; 4]>,
    ) {
        self.evaluate_bones_zup_blended_into(skan, bone_map, pose, scratch_skan_world, out_bones);
        self.skin_from_bones_zup_into(out_bones, out_verts, scratch_qv);
    }

    pub fn skin_pose_with_bones(
        &self,
        skan: Option<&SkanTag>,
        pose: SkanPoseBlend,
    ) -> (Vec<ModelVertex>, Vec<Mat4Cols>) {
        let mut verts = Vec::with_capacity(self.vwc.len());
        let mut bones = Vec::with_capacity(self.bone_names.len());
        let mut scratch_skan = Vec::new();
        let mut scratch_qv = Vec::new();
        self.skin_pose_into(
            skan,
            None,
            pose,
            &mut verts,
            &mut bones,
            &mut scratch_skan,
            &mut scratch_qv,
        );
        (verts, bones)
    }

    pub fn skin_frame(
        &self,
        skan: Option<&SkanTag>,
        anim_index: usize,
        frame_index: usize,
    ) -> Vec<ModelVertex> {
        self.skin_frame_with_bones(skan, anim_index, frame_index).0
    }

    pub fn skin_frame_with_bones(
        &self,
        skan: Option<&SkanTag>,
        anim_index: usize,
        frame_index: usize,
    ) -> (Vec<ModelVertex>, Vec<Mat4Cols>) {
        self.skin_pose_with_bones(skan, SkanPoseBlend::integer(anim_index, frame_index, false))
    }
}

pub fn skin_skmd_part_by_anim(
    part: &SkmdPart,
    skan: Option<&SkanTag>,
    anim_index: usize,
    frame_index: usize,
) -> Option<(Vec<ModelVertex>, Vec<u32>)> {
    let prepared = PreparedSkmdPart::from_part(part)?;
    let vertices = prepared.skin_frame(skan, anim_index, frame_index);
    Some((vertices, prepared.indices))
}

pub fn skin_skmd_part(
    part: &SkmdPart,
    skan: Option<&SkanTag>,
    preferred_state: &str,
    frame_index: usize,
) -> Option<(Vec<ModelVertex>, Vec<u32>)> {
    let anim_idx = skan
        .and_then(|s| resolve_skan_state_anim(s, preferred_state))
        .unwrap_or(0);
    skin_skmd_part_by_anim(part, skan, anim_idx, frame_index)
}
