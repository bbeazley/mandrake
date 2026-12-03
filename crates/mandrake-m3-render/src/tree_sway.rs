use std::collections::HashMap;

use mandrake_tag::m3::SkmdPart;
use mandrake_view::model::ModelVertex;

pub type Mat4Cols = [[f32; 4]; 4];

const ROOT_FLEXIBILITY: f32 = 0.0025;
const CHILD_FLEXIBILITY_FACTOR: f32 = 1.0 / 0.9;
const ROOT_SPRING_K: f32 = 30.0;
const CHILD_SPRING_FACTOR: f32 = 0.9;
const MAX_BEND_COS: f32 = 0.8;
const BLAST_DECAY: f32 = 0.96;
const BLAST_OSC_STEP: f64 = std::f64::consts::TAU / 16.0;
const WIND_GUST_STEP: f64 = std::f64::consts::TAU / 128.0;
const WIND_VEL_SCALE: f64 = 1.0e-6;
const AMBIENT_FLUTTER: f64 = 0.1;
const DAMAGE_FLAG_DELAYED_EXPLOSION: u16 = 0x0002;
const DAMAGE_FLAG_AREA: u16 = 0x1000;

#[derive(Clone, Debug)]
struct SwayBoneDef {
    parent: i16,
    has_children: bool,
    flexibility: f32,
    spring_k: f32,
    bind_pos: [f32; 3],
    rest_x: [f32; 3],
    rest_z: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
struct SwayBoneQv {
    bone_index: usize,
    qv_start: usize,
    count: usize,
}

#[derive(Clone, Debug)]
pub struct SkmdSwayMesh {
    bones: Vec<SwayBoneDef>,
    bone_qvs: Vec<SwayBoneQv>,
    quadverts: Vec<[f32; 4]>,
    wrefs: Vec<u16>,
    vwc: Vec<u8>,
    uvs: Vec<[f32; 2]>,
    scale: f32,
}

impl SkmdSwayMesh {
    pub fn from_part(part: &SkmdPart) -> Option<Self> {
        let data = &part.raw_data;
        let bone_count = usize::from(part.bone_count);
        let max_v = usize::from(part.vertex_count);
        let lod_count = usize::from(part.group_count);
        if bone_count == 0 || max_v == 0 || lod_count == 0 || lod_count > SkmdPart::MAX_GROUPS {
            return None;
        }

        let bones_end = SkmdPart::HEADER_SIZE.checked_add(bone_count.checked_mul(0xb0)?)?;
        if bones_end > data.len() {
            return None;
        }
        let mut bones = Vec::with_capacity(bone_count);
        for i in 0..bone_count {
            let base = SkmdPart::HEADER_SIZE.checked_add(i.checked_mul(0xb0)?)?;
            if base.checked_add(100)? > data.len() {
                return None;
            }
            let parent = be_i16(data, base + 68)?;
            let q = quat_normalize([
                be_f32(data, base + 72)?,
                be_f32(data, base + 76)?,
                be_f32(data, base + 80)?,
                be_f32(data, base + 84)?,
            ]);
            let bind_pos = [
                be_f32(data, base + 88)?,
                be_f32(data, base + 92)?,
                be_f32(data, base + 96)?,
            ];
            let rot = quat_to_rot3_row_major(q);
            let (parent_flex, parent_spring) = if parent >= 0 && (parent as usize) < bones.len() {
                let pb: &SwayBoneDef = &bones[parent as usize];
                (pb.flexibility, pb.spring_k)
            } else {
                (ROOT_FLEXIBILITY, ROOT_SPRING_K)
            };
            bones.push(SwayBoneDef {
                parent,
                has_children: false,
                flexibility: parent_flex * CHILD_FLEXIBILITY_FACTOR,
                spring_k: parent_spring * CHILD_SPRING_FACTOR,
                bind_pos,
                rest_x: rot[0],
                rest_z: rot[2],
            });
        }
        for i in 0..bone_count {
            let p = bones[i].parent;
            if p >= 0 && (p as usize) < bone_count {
                bones[p as usize].has_children = true;
            }
        }

        let uv_off = bones_end.checked_add(15)? & !15;
        if uv_off.checked_add(max_v.checked_mul(8)?)? > data.len() {
            return None;
        }
        let mut uvs = Vec::with_capacity(max_v);
        for v in 0..max_v {
            let off = uv_off.checked_add(v.checked_mul(8)?)?;
            uvs.push([be_f32(data, off)?, be_f32(data, off.checked_add(4)?)?]);
        }

        let lod_idx = lod_count - 1;
        let desc_base = SkmdPart::GROUP_TABLE_OFFSET.checked_add(lod_idx.checked_mul(16)?)?;
        let lod_max_v = usize::from(be_u16(data, desc_base)?);
        let lod_min_v = usize::from(be_u16(data, desc_base.checked_add(2)?)?);
        let lod_off = usize::try_from(le_u32(data, desc_base.checked_add(4)?)?).ok()?;
        if lod_off.checked_add(0x24)? > data.len() || lod_min_v == 0 || lod_max_v > max_v {
            return None;
        }

        let qv_cnt = usize::from(be_u16(data, lod_off)?);
        let tri_cnt = usize::from(be_u16(data, lod_off.checked_add(4)?)?);
        let wref_cnt = usize::from(be_u16(data, lod_off.checked_add(6)?)?);
        if tri_cnt == 0 || qv_cnt == 0 {
            return None;
        }

        let tris_off = lod_off.checked_add(0x24)?;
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
            let base = qv_off.checked_add(qi.checked_mul(16)?)?;
            quadverts.push([
                be_f32(data, base)?,
                be_f32(data, base.checked_add(4)?)?,
                be_f32(data, base.checked_add(8)?)?,
                be_f32(data, base.checked_add(12)?)?,
            ]);
        }

        let mut bone_qvs = Vec::with_capacity(bone_count);
        let mut cursor = 0usize;
        for b in 0..bone_count {
            let count = usize::from(be_u16(data, wpb_off.checked_add(b.checked_mul(2)?)?)?);
            let padded = count.checked_add(3)? & !3;
            let clamped = count.min(qv_cnt.saturating_sub(cursor));
            if clamped > 0 {
                bone_qvs.push(SwayBoneQv {
                    bone_index: b,
                    qv_start: cursor,
                    count: clamped,
                });
            }
            cursor = cursor.saturating_add(padded);
        }

        let mut vwc = Vec::with_capacity(lod_min_v);
        for v in 0..lod_min_v {
            vwc.push(*data.get(vwc_off.checked_add(v)?)?);
        }

        let mut wrefs = Vec::with_capacity(wref_cnt);
        for w in 0..wref_cnt {
            wrefs.push(be_u16(data, wref_off.checked_add(w.checked_mul(2)?)?)?);
        }

        let scale = if part.scale.is_finite() && part.scale > 0.0 {
            part.scale
        } else {
            1.0
        };

        Some(Self {
            bones,
            bone_qvs,
            quadverts,
            wrefs,
            vwc,
            uvs,
            scale,
        })
    }

    pub fn bone_count(&self) -> usize {
        self.bones.len()
    }

    pub fn skin_with_bones(
        &self,
        bones: &[Mat4Cols],
        out_verts: &mut Vec<ModelVertex>,
        scratch_qv: &mut Vec<[f32; 4]>,
    ) {
        scratch_qv.clear();
        scratch_qv.resize(self.quadverts.len(), [0.0f32; 4]);
        for bq in &self.bone_qvs {
            let Some(&m) = bones.get(bq.bone_index) else {
                continue;
            };
            for qi in bq.qv_start..bq.qv_start + bq.count {
                scratch_qv[qi] = mat4_mul_vec4(m, self.quadverts[qi]);
            }
        }

        out_verts.clear();
        out_verts.reserve(self.vwc.len());
        let mut wref_cursor = 0usize;
        for (v, &n_weights) in self.vwc.iter().enumerate() {
            let n_w = usize::from(n_weights);
            let mut pos_sum = [0.0f32; 3];
            let mut norm_sum = [0.0f32; 3];
            for _ in 0..n_w {
                let Some(&p_idx) = self.wrefs.get(wref_cursor) else {
                    break;
                };
                wref_cursor += 1;
                if let Some(p) = scratch_qv.get(usize::from(p_idx)) {
                    pos_sum[0] += p[0];
                    pos_sum[1] += p[1];
                    pos_sum[2] += p[2];
                }
            }
            for _ in 0..n_w {
                let Some(&n_idx) = self.wrefs.get(wref_cursor) else {
                    break;
                };
                wref_cursor += 1;
                if let Some(n) = scratch_qv.get(usize::from(n_idx)) {
                    norm_sum[0] += n[0];
                    norm_sum[1] += n[1];
                    norm_sum[2] += n[2];
                }
            }
            let n_unit = vec3_normalize(norm_sum);
            let pos = [
                pos_sum[0] * self.scale,
                pos_sum[2] * self.scale,
                -pos_sum[1] * self.scale,
            ];
            let normal = [-n_unit[0], -n_unit[2], n_unit[1]];
            let uv = self.uvs.get(v).copied().unwrap_or([0.0, 0.0]);
            out_verts.push(ModelVertex::new(pos, normal, uv));
        }
    }
}

#[derive(Clone, Debug)]
pub struct TreeSwayInstance {
    root_pos: [f32; 3],
    root_rot: [[f32; 3]; 3],
    blast_force: [f32; 3],
    cur_z: Vec<[f32; 3]>,
    prev_bones: Vec<Mat4Cols>,
    curr_bones: Vec<Mat4Cols>,
    model_rots: Vec<[[f32; 3]; 3]>,
    model_poss: Vec<[f32; 3]>,
    local_winds: Vec<[f32; 3]>,
    last_stepped_tick: Option<u32>,
    max_bone_delta: f32,
}

impl TreeSwayInstance {
    pub fn new(mesh: &SkmdSwayMesh, x: i32, y: i32, z: i32, facing: u16) -> Self {
        let yaw = (f32::from(facing) / 65536.0) * std::f32::consts::TAU;
        let (sy, cy) = yaw.sin_cos();
        let root_rot = [[-sy, -cy, 0.0], [cy, -sy, 0.0], [0.0, 0.0, 1.0]];
        let root_pos = [x as f32 / 512.0, y as f32 / 512.0, z as f32 / 512.0];
        let n = mesh.bones.len();
        let cur_z: Vec<[f32; 3]> = mesh.bones.iter().map(|b| b.rest_z).collect();
        let mut inst = Self {
            root_pos,
            root_rot,
            blast_force: [0.0; 3],
            cur_z,
            prev_bones: vec![MAT4_IDENTITY; n],
            curr_bones: vec![MAT4_IDENTITY; n],
            model_rots: vec![ROT3_IDENTITY; n],
            model_poss: vec![[0.0; 3]; n],
            local_winds: vec![[0.0; 3]; n],
            last_stepped_tick: None,
            max_bone_delta: 0.0,
        };
        inst.rebuild_bones(mesh);
        inst.prev_bones.copy_from_slice(&inst.curr_bones);
        inst
    }

    pub fn blast_force(&self) -> [f32; 3] {
        self.blast_force
    }

    pub fn current_bones(&self) -> &[Mat4Cols] {
        &self.curr_bones
    }

    pub fn last_stepped_tick(&self) -> Option<u32> {
        self.last_stepped_tick
    }

    pub fn max_bone_delta(&self) -> f32 {
        self.max_bone_delta
    }

    pub fn has_blast(&self) -> bool {
        self.blast_force != [0.0; 3]
    }

    pub fn apply_explosion_impulse(
        &mut self,
        tree_pos: [i32; 3],
        min_z: i16,
        max_z: i16,
        origin: [i32; 3],
        knockback_speed: i16,
    ) {
        if knockback_speed <= 0 {
            return;
        }
        let dx = (i64::from(tree_pos[0]) - i64::from(origin[0])) as f32 / 512.0;
        let dy = (i64::from(tree_pos[1]) - i64::from(origin[1])) as f32 / 512.0;
        let mid_z = i64::from(tree_pos[2]) + ((i64::from(min_z) + i64::from(max_z)) >> 1);
        let dz = (mid_z - i64::from(origin[2])) as f32 / 512.0;
        let len_sq = dx * dx + dy * dy + dz * dz;
        if len_sq > 1e-12 {
            let scale = f32::from(knockback_speed) / len_sq.sqrt();
            self.blast_force = [dx * scale, dy * scale, dz * scale];
        }
    }

    pub fn step(&mut self, mesh: &SkmdSwayMesh, sim_tick: u32, wind_velocity: [i32; 3]) {
        if self.cur_z.len() != mesh.bones.len() {
            return;
        }
        self.prev_bones.copy_from_slice(&self.curr_bones);
        self.last_stepped_tick = Some(sim_tick);

        // The original engine starts its sway clock at 180 and uses negative blast scaling
        // because row 2 of the local rotation matrix tilts opposite to the +Z tip deflection.
        let sway_clock = sim_tick.wrapping_add(180);
        let blast_osc = (((sway_clock & 0x0f) as f64 * BLAST_OSC_STEP).sin() * 0.5 + 1.0) * (-0.2);

        let mut wx = f64::from(wind_velocity[0]) * WIND_VEL_SCALE
            + blast_osc * f64::from(self.blast_force[0]);
        let mut wy = f64::from(wind_velocity[1]) * WIND_VEL_SCALE
            + blast_osc * f64::from(self.blast_force[1]);
        let mut wz = f64::from(wind_velocity[2]) * WIND_VEL_SCALE
            + blast_osc * f64::from(self.blast_force[2]);

        self.blast_force[0] *= BLAST_DECAY;
        self.blast_force[1] *= BLAST_DECAY;
        self.blast_force[2] *= BLAST_DECAY;
        if self.blast_force[0].abs() < 1e-6 {
            self.blast_force[0] = 0.0;
        }
        if self.blast_force[1].abs() < 1e-6 {
            self.blast_force[1] = 0.0;
        }
        if self.blast_force[2].abs() < 1e-6 {
            self.blast_force[2] = 0.0;
        }

        let w_len_sq = wx * wx + wy * wy + wz * wz;
        if w_len_sq > 0.0 {
            let inv_len_sq = 1.0 / w_len_sq;
            let phase = (sway_clock & 0x7f) as f64 * WIND_GUST_STEP
                + inv_len_sq
                    * (wx * f64::from(self.root_pos[0])
                        + wy * f64::from(self.root_pos[1])
                        + wz * f64::from(self.root_pos[2]));
            let gust = 1.0 + phase.sin() * 0.2;
            wx *= gust;
            wy *= gust;
            wz *= gust;
        }

        let world_force = [
            (wx + AMBIENT_FLUTTER * f64::from(self.root_pos[0]).sin()) as f32,
            (wy + AMBIENT_FLUTTER * f64::from(self.root_pos[1]).sin()) as f32,
            wz as f32,
        ];
        let root_local_wind = rot3_transpose_mul_vec(self.root_rot, world_force);

        for (i, bone) in mesh.bones.iter().enumerate() {
            let parent_idx = if bone.parent >= 0 && (bone.parent as usize) < i {
                Some(bone.parent as usize)
            } else {
                None
            };
            let parent_wind = parent_idx.map_or(root_local_wind, |p| self.local_winds[p]);

            let cz = self.cur_z[i];
            let rz = bone.rest_z;
            let ax = ((rz[0] - cz[0]) * bone.spring_k + parent_wind[0]) * bone.flexibility;
            let ay = ((rz[1] - cz[1]) * bone.spring_k + parent_wind[1]) * bone.flexibility;
            let az = ((rz[2] - cz[2]) * bone.spring_k + parent_wind[2]) * bone.flexibility;

            let dot_ac = ax * cz[0] + ay * cz[1] + az * cz[2];
            let mut nz = [
                cz[0] + (ax - dot_ac * cz[0]),
                cz[1] + (ay - dot_ac * cz[1]),
                cz[2] + (az - dot_ac * cz[2]),
            ];
            let deficit = MAX_BEND_COS - (nz[0] * rz[0] + nz[1] * rz[1] + nz[2] * rz[2]);
            if deficit > 0.0 {
                nz[0] += deficit * rz[0];
                nz[1] += deficit * rz[1];
                nz[2] += deficit * rz[2];
            }
            let nz = vec3_normalize_fallback(nz, rz);
            self.cur_z[i] = nz;

            let local_rot = basis_from_z_and_ref_x(nz, bone.rest_x);
            let (m_rot, m_pos) = if let Some(p) = parent_idx {
                let p_rot = self.model_rots[p];
                let p_pos = self.model_poss[p];
                let off = rot3_mul_vec(p_rot, bone.bind_pos);
                (
                    rot3_mul(p_rot, local_rot),
                    [p_pos[0] + off[0], p_pos[1] + off[1], p_pos[2] + off[2]],
                )
            } else {
                (local_rot, bone.bind_pos)
            };
            self.model_rots[i] = m_rot;
            self.model_poss[i] = m_pos;
            if bone.has_children {
                self.local_winds[i] = rot3_transpose_mul_vec(m_rot, root_local_wind);
            }
            self.curr_bones[i] = mat4_from_rot3_row_major_pos(m_rot, m_pos);
        }
        let mut max_delta = 0.0f32;
        for (a, b) in self.prev_bones.iter().zip(&self.curr_bones) {
            for col in 0..4 {
                for row in 0..4 {
                    max_delta = max_delta.max((a[col][row] - b[col][row]).abs());
                }
            }
        }
        self.max_bone_delta = max_delta;
    }

    pub fn interpolated_bones(&self, alpha: f32, out: &mut Vec<Mat4Cols>) {
        let t = alpha.clamp(0.0, 1.0);
        out.clear();
        out.reserve(self.curr_bones.len());
        if t >= 1.0 - 1e-4 {
            out.extend_from_slice(&self.curr_bones);
            return;
        }
        if t <= 1e-4 {
            out.extend_from_slice(&self.prev_bones);
            return;
        }
        let inv = 1.0 - t;
        for (a, b) in self.prev_bones.iter().zip(&self.curr_bones) {
            let mut c0 = [
                a[0][0] * inv + b[0][0] * t,
                a[0][1] * inv + b[0][1] * t,
                a[0][2] * inv + b[0][2] * t,
            ];
            let mut c1 = [
                a[1][0] * inv + b[1][0] * t,
                a[1][1] * inv + b[1][1] * t,
                a[1][2] * inv + b[1][2] * t,
            ];
            let mut c2 = [
                a[2][0] * inv + b[2][0] * t,
                a[2][1] * inv + b[2][1] * t,
                a[2][2] * inv + b[2][2] * t,
            ];
            c0 = vec3_normalize(c0);
            c1 = vec3_normalize(c1);
            c2 = vec3_normalize(c2);
            let tx = a[3][0] * inv + b[3][0] * t;
            let ty = a[3][1] * inv + b[3][1] * t;
            let tz = a[3][2] * inv + b[3][2] * t;
            out.push([
                [c0[0], c0[1], c0[2], 0.0],
                [c1[0], c1[1], c1[2], 0.0],
                [c2[0], c2[1], c2[2], 0.0],
                [tx, ty, tz, 1.0],
            ]);
        }
    }

    fn rebuild_bones(&mut self, mesh: &SkmdSwayMesh) {
        for (i, bone) in mesh.bones.iter().enumerate() {
            let local_rot = basis_from_z_and_ref_x(self.cur_z[i], bone.rest_x);
            let (m_rot, m_pos) = if bone.parent >= 0 && (bone.parent as usize) < i {
                let p = bone.parent as usize;
                let p_rot = self.model_rots[p];
                let p_pos = self.model_poss[p];
                let off = rot3_mul_vec(p_rot, bone.bind_pos);
                (
                    rot3_mul(p_rot, local_rot),
                    [p_pos[0] + off[0], p_pos[1] + off[1], p_pos[2] + off[2]],
                )
            } else {
                (local_rot, bone.bind_pos)
            };
            self.model_rots[i] = m_rot;
            self.model_poss[i] = m_pos;
            self.curr_bones[i] = mat4_from_rot3_row_major_pos(m_rot, m_pos);
        }
        let mut max_delta = 0.0f32;
        for (a, b) in self.prev_bones.iter().zip(&self.curr_bones) {
            for col in 0..4 {
                for row in 0..4 {
                    max_delta = max_delta.max((a[col][row] - b[col][row]).abs());
                }
            }
        }
        self.max_bone_delta = max_delta;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExplosionWaveInput {
    pub slot_index: usize,
    pub alive: bool,
    pub origin: [i32; 3],
    pub current_radius: i16,
    pub max_radius: i32,
    pub rate_of_expansion: i16,
    pub damage_min: i16,
    pub damage_delta: i16,
    pub velocity_scale: i16,
    pub flags: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct ExplosionWaveSlice {
    pub origin: [i32; 3],
    pub prev_radius: i32,
    pub cur_radius: i32,
    pub max_radius: i32,
    pub damage_min: i16,
    pub damage_delta: i16,
    pub velocity_scale: i16,
}

impl ExplosionWaveSlice {
    pub fn knockback_for_tree(
        &self,
        tree_x: i32,
        tree_y: i32,
        tree_z: i32,
        col_radius: i16,
        min_z: i16,
        max_z: i16,
    ) -> Option<i16> {
        let d2 = (i64::from(distance_2d(self.origin[0], self.origin[1], tree_x, tree_y))
            - i64::from(col_radius))
        .max(0);
        let z_min = i64::from(tree_z) + i64::from(min_z);
        let z_max = i64::from(tree_z) + i64::from(max_z);
        let origin_z = i64::from(self.origin[2]);
        let dist = if origin_z < z_min {
            let dz = z_min - origin_z;
            isqrt_i64(d2.saturating_mul(d2).saturating_add(dz.saturating_mul(dz)))
        } else if origin_z > z_max {
            let dz = origin_z - z_max;
            isqrt_i64(d2.saturating_mul(d2).saturating_add(dz.saturating_mul(dz)))
        } else {
            d2.min(i64::from(i32::MAX)) as i32
        };

        if dist >= self.max_radius || dist < self.prev_radius || dist >= self.cur_radius {
            return None;
        }
        let scale = if self.max_radius > 0 {
            let dist64 = i64::from(dist);
            let num = (dist64 - (dist64 >> 2)) << 8;
            (0x100i64 - (num / i64::from(self.max_radius))).max(0)
        } else {
            0x100i64
        };
        let base = i64::from(self.damage_min) + (i64::from(self.damage_delta) >> 1);
        let amount = ((base.saturating_mul(scale)) >> 8).max(0);
        let speed =
            ((i64::from(self.velocity_scale).saturating_mul(amount)) >> 12).clamp(0, 0x100) as i16;
        if speed > 0 { Some(speed) } else { None }
    }
}

#[derive(Clone, Copy, Debug)]
struct TrackedExplosionSlot {
    origin: [i32; 3],
    max_radius: i32,
    last_radius: i32,
    last_epoch: u64,
}

#[derive(Default, Debug)]
pub struct ExplosionWaveTracker {
    slots: HashMap<usize, TrackedExplosionSlot>,
    epoch: u64,
}

impl ExplosionWaveTracker {
    pub fn reset(&mut self) {
        self.slots.clear();
        self.epoch = 0;
    }

    pub fn advance(
        &mut self,
        explosions: &[ExplosionWaveInput],
        out: &mut Vec<ExplosionWaveSlice>,
    ) {
        out.clear();
        self.epoch = self.epoch.wrapping_add(1);
        let epoch = self.epoch;
        for e in explosions {
            if !e.alive {
                continue;
            }
            let is_blast =
                (e.flags & DAMAGE_FLAG_DELAYED_EXPLOSION) != 0 && (e.flags & DAMAGE_FLAG_AREA) == 0;
            let cur_r = i32::from(e.current_radius);
            let prev_entry = self.slots.get(&e.slot_index).copied();
            let same_explosion = prev_entry.is_some_and(|p| {
                p.origin == e.origin && p.max_radius == e.max_radius && cur_r >= p.last_radius
            });
            let prev_r = if same_explosion {
                prev_entry.unwrap().last_radius
            } else {
                0
            };
            self.slots.insert(
                e.slot_index,
                TrackedExplosionSlot {
                    origin: e.origin,
                    max_radius: e.max_radius,
                    last_radius: cur_r,
                    last_epoch: epoch,
                },
            );
            if !is_blast || e.max_radius <= 0 || cur_r <= prev_r {
                continue;
            }
            out.push(ExplosionWaveSlice {
                origin: e.origin,
                prev_radius: prev_r,
                cur_radius: cur_r,
                max_radius: e.max_radius,
                damage_min: e.damage_min,
                damage_delta: e.damage_delta,
                velocity_scale: e.velocity_scale,
            });
        }
        self.slots.retain(|_, slot| slot.last_epoch == epoch);
    }
}

const MAT4_IDENTITY: Mat4Cols = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

const ROT3_IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn be_u16(data: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(off..off + 2)?.try_into().ok()?))
}

fn be_i16(data: &[u8], off: usize) -> Option<i16> {
    Some(i16::from_be_bytes(data.get(off..off + 2)?.try_into().ok()?))
}

fn le_u32(data: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(off..off + 4)?.try_into().ok()?))
}

fn be_f32(data: &[u8], off: usize) -> Option<f32> {
    Some(f32::from_be_bytes(data.get(off..off + 4)?.try_into().ok()?))
}

fn quat_normalize(q: [f32; 4]) -> [f32; 4] {
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if len > 1e-8 {
        [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn quat_to_rot3_row_major(q: [f32; 4]) -> [[f32; 3]; 3] {
    let [x, y, z, w] = q;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;
    [
        [1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy)],
        [2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx)],
        [2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy)],
    ]
}

fn vec3_normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-8 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn vec3_normalize_fallback(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-8 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        fallback
    }
}

fn vec3_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn basis_from_z_and_ref_x(cur_z: [f32; 3], ref_x: [f32; 3]) -> [[f32; 3]; 3] {
    let y_raw = vec3_cross(cur_z, ref_x);
    let y_len_sq = y_raw[0] * y_raw[0] + y_raw[1] * y_raw[1] + y_raw[2] * y_raw[2];
    let new_y = if y_len_sq > 1e-10 {
        let inv = 1.0 / y_len_sq.sqrt();
        [y_raw[0] * inv, y_raw[1] * inv, y_raw[2] * inv]
    } else {
        let alt = if cur_z[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        vec3_normalize(vec3_cross(cur_z, alt))
    };
    let new_x = vec3_cross(new_y, cur_z);
    [new_x, new_y, cur_z]
}

fn rot3_mul(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut out = [[0.0f32; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    out
}

fn rot3_mul_vec(r: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        r[0][0] * v[0] + r[0][1] * v[1] + r[0][2] * v[2],
        r[1][0] * v[0] + r[1][1] * v[1] + r[1][2] * v[2],
        r[2][0] * v[0] + r[2][1] * v[1] + r[2][2] * v[2],
    ]
}

fn rot3_transpose_mul_vec(r: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        r[0][0] * v[0] + r[1][0] * v[1] + r[2][0] * v[2],
        r[0][1] * v[0] + r[1][1] * v[1] + r[2][1] * v[2],
        r[0][2] * v[0] + r[1][2] * v[1] + r[2][2] * v[2],
    ]
}

fn mat4_from_rot3_row_major_pos(r: [[f32; 3]; 3], pos: [f32; 3]) -> Mat4Cols {
    [
        [r[0][0], r[1][0], r[2][0], 0.0],
        [r[0][1], r[1][1], r[2][1], 0.0],
        [r[0][2], r[1][2], r[2][2], 0.0],
        [pos[0], pos[1], pos[2], 1.0],
    ]
}

fn mat4_mul_vec4(m: Mat4Cols, v: [f32; 4]) -> [f32; 4] {
    [
        m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2] + m[3][0] * v[3],
        m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2] + m[3][1] * v[3],
        m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2] + m[3][2] * v[3],
        m[0][3] * v[0] + m[1][3] * v[1] + m[2][3] * v[2] + m[3][3] * v[3],
    ]
}

fn distance_2d(ax: i32, ay: i32, bx: i32, by: i32) -> i32 {
    let dx = (i64::from(bx) - i64::from(ax)).unsigned_abs() as u128;
    let dy = (i64::from(by) - i64::from(ay)).unsigned_abs() as u128;
    (dx * dx + dy * dy).isqrt().min(i32::MAX as u128) as i32
}

fn isqrt_i64(v: i64) -> i32 {
    if v <= 0 {
        return 0;
    }
    (v as u64).isqrt().min(i32::MAX as u64) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_two_bone_tree() -> SkmdSwayMesh {
        SkmdSwayMesh {
            bones: vec![
                SwayBoneDef {
                    parent: -1,
                    has_children: true,
                    flexibility: ROOT_FLEXIBILITY * CHILD_FLEXIBILITY_FACTOR,
                    spring_k: ROOT_SPRING_K * CHILD_SPRING_FACTOR,
                    bind_pos: [0.0, 0.0, 0.0],
                    rest_x: [1.0, 0.0, 0.0],
                    rest_z: [0.0, 0.0, 1.0],
                },
                SwayBoneDef {
                    parent: 0,
                    has_children: false,
                    flexibility: ROOT_FLEXIBILITY
                        * CHILD_FLEXIBILITY_FACTOR
                        * CHILD_FLEXIBILITY_FACTOR,
                    spring_k: ROOT_SPRING_K * CHILD_SPRING_FACTOR * CHILD_SPRING_FACTOR,
                    bind_pos: [0.0, 0.0, 2.0],
                    rest_x: [1.0, 0.0, 0.0],
                    rest_z: [0.0, 0.0, 1.0],
                },
            ],
            bone_qvs: Vec::new(),
            quadverts: Vec::new(),
            wrefs: Vec::new(),
            vwc: Vec::new(),
            uvs: Vec::new(),
            scale: 1.0,
        }
    }

    #[test]
    fn blast_bends_tree_away_from_explosion_and_decays_cleanly() {
        let mesh = synthetic_two_bone_tree();
        // Tree at (5120, 0, 0), facing = 0x4000 so model +X aligns with world +X and +Z is up.
        let mut tree = TreeSwayInstance::new(&mesh, 5120, 0, 0, 0x4000);
        let rest_tip = tree.current_bones()[1][3];
        assert!((rest_tip[0]).abs() < 1e-5);
        assert!((rest_tip[2] - 2.0).abs() < 1e-5);

        // Explosion at (4608, 0, 0), i.e. 1 world unit in -X from the tree, pushes tree toward +X.
        tree.apply_explosion_impulse([5120, 0, 0], 0, 1024, [4608, 0, 0], 180);
        assert!(tree.blast_force()[0] > 100.0);

        let mut max_disp_x = 0.0f32;
        for tick in 1..=20 {
            tree.step(&mesh, tick, [0, 0, 0]);
            let tip = tree.current_bones()[1][3];
            // Model frame rotated by root_rot: transform tip delta into world space.
            let world_tip = rot3_mul_vec(tree.root_rot, [tip[0], tip[1], tip[2]]);
            if world_tip[0] > max_disp_x {
                max_disp_x = world_tip[0];
            }
        }
        assert!(
            max_disp_x > 0.25,
            "expected tree canopy to visibly bend away from explosion (+X), got max_disp_x={max_disp_x}"
        );

        for tick in 21..=240 {
            tree.step(&mesh, tick, [0, 0, 0]);
        }
        let settled_tip = tree.current_bones()[1][3];
        let settled_world = rot3_mul_vec(
            tree.root_rot,
            [settled_tip[0], settled_tip[1], settled_tip[2]],
        );
        assert!(
            settled_world[0].abs() < 0.05,
            "expected tree sway to decay back toward rest pose, got {settled_world:?}"
        );
        assert!(tree.blast_force()[0] < 0.05);
    }

    #[test]
    fn explosion_wave_tracker_hits_tree_once_per_blast() {
        let mut tracker = ExplosionWaveTracker::default();
        let mut slices = Vec::new();
        let blast = ExplosionWaveInput {
            slot_index: 0,
            alive: true,
            origin: [1000, 1000, 0],
            current_radius: 600,
            max_radius: 1500,
            rate_of_expansion: 600,
            damage_min: 100,
            damage_delta: 0,
            velocity_scale: 4096,
            flags: DAMAGE_FLAG_DELAYED_EXPLOSION,
        };
        tracker.advance(&[blast], &mut slices);
        assert_eq!(slices.len(), 1);
        assert!(
            slices[0]
                .knockback_for_tree(1400, 1000, 0, 0, 0, 512)
                .is_some()
        );
        assert!(
            slices[0]
                .knockback_for_tree(2000, 1000, 0, 0, 0, 512)
                .is_none()
        );

        let blast_t2 = ExplosionWaveInput {
            current_radius: 1200,
            ..blast
        };
        tracker.advance(&[blast_t2], &mut slices);
        assert_eq!(slices.len(), 1);
        assert!(
            slices[0]
                .knockback_for_tree(1400, 1000, 0, 0, 0, 512)
                .is_none()
        );
        assert!(
            slices[0]
                .knockback_for_tree(2000, 1000, 0, 0, 0, 512)
                .is_some()
        );

        let blast_done = ExplosionWaveInput {
            alive: false,
            current_radius: 1200,
            ..blast
        };
        tracker.advance(&[blast_done], &mut slices);
        assert!(slices.is_empty());
        assert!(
            tracker.slots.is_empty(),
            "dead explosion slots must be pruned"
        );
    }

    #[test]
    fn explosion_wave_handles_extreme_i32_coordinates_without_overflow() {
        let slice = ExplosionWaveSlice {
            origin: [i32::MAX, i32::MAX, i32::MIN],
            prev_radius: 0,
            cur_radius: i32::MAX,
            max_radius: i32::MAX,
            damage_min: i16::MAX,
            damage_delta: i16::MAX,
            velocity_scale: i16::MAX,
        };
        let _ =
            slice.knockback_for_tree(i32::MIN, i32::MIN, i32::MAX, i16::MIN, i16::MIN, i16::MAX);
    }
}
