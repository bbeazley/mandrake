use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_tag::m3::{SkmdBone, SkmdPart};

use super::math::{
    MAT4_IDENTITY, Mat4Cols, mat4_from_unit_quat_translation, mat4_mul, quat_normalize, quat_slerp,
    vec3_dot, vec3_lerp, vec3_normalize,
};
use super::skinning::PreparedSkmdPart;

pub const RAGDOLL_FIXED_DT: f32 = 1.0 / 60.0;
pub const RAGDOLL_MAX_FRAME_DT: f32 = 0.05;
pub const REANIMATION_BLEND_DURATION: f32 = 0.30;

const SUBSTEPS: usize = 8;
const PROP_SUBSTEPS: usize = 4;
const QUAT_IDENTITY: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const MAX_BODY_SPEED: f32 = 40.0;
const MAX_BODY_OMEGA: f32 = 25.0;
const MAX_IMPACT_SPEED: f32 = 256.0;
const IMPACT_SPEED_TO_WORLD: f32 = 10.5 / MAX_IMPACT_SPEED;
const MAX_CORE_SPHERES: usize = 8;
const DEFAULT_GRID_CELL_SIZE: f32 = 2.0;
const JOINT_LINEAR_DAMPING: f32 = 4.5;
const CONTACT_SPIN_DAMPING: f32 = 4.0;
const CONTACT_ROLL_FRICTION: f32 = 0.6;
pub const DETACHED_PROP_FRICTION: f32 = 0.65;
pub const DETACHED_PROP_RESTITUTION: f32 = 0.30;
pub const WATER_SPLASH_MIN_SPEED: f32 = 0.75;
const RAGDOLL_SPLASH_COOLDOWN: f32 = 0.15;
const MAX_PROP_ANG_SPEED: f32 = 24.0;
const PROP_SLEEP_ANG_SPEED: f32 = 0.35;

pub type CorpseId = u64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterEntryEvent {
    pub pos_world: [f32; 3],
    pub downward_speed: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainSample {
    pub ground_y: f32,
    pub ground_normal: [f32; 3],
    pub water_y: Option<f32>,
}

pub trait RagdollTerrainQuery {
    fn sample(&self, x: f32, z: f32) -> TerrainSample;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RagdollConfig {
    pub gravity: f32,
    pub air_drag: f32,
    pub angular_air_drag: f32,
    pub water_buoyancy: f32,
    pub water_drag: f32,
    pub active_blend_duration: f32,
    pub active_blend_stiffness: f32,
    pub tether_free_radius: f32,
    pub tether_max_radius: f32,
    pub tether_compliance: f32,
    pub corpse_friction: f32,
    pub corpse_restitution: f32,
    pub terrain_friction: f32,
    pub terrain_restitution: f32,
    pub restitution_velocity_threshold: f32,
    pub sleep_speed_threshold: f32,
    pub sleep_ang_speed_threshold: f32,
    pub sleep_quiet_duration: f32,
    pub sleep_hard_cap: f32,
    pub pelvis_separation_compliance: f32,
    pub max_pile_height_factor: f32,
}

impl Default for RagdollConfig {
    fn default() -> Self {
        Self {
            gravity: 12.0,
            air_drag: 0.4,
            angular_air_drag: 0.9,
            water_buoyancy: 7.5,
            water_drag: 5.0,
            active_blend_duration: 0.18,
            active_blend_stiffness: 75.0,
            tether_free_radius: 1.5,
            tether_max_radius: 2.2,
            tether_compliance: 5e-4,
            corpse_friction: 0.95,
            corpse_restitution: 0.0,
            terrain_friction: 0.85,
            terrain_restitution: 0.10,
            restitution_velocity_threshold: 0.35,
            sleep_speed_threshold: 0.06,
            sleep_ang_speed_threshold: 0.30,
            sleep_quiet_duration: 0.45,
            sleep_hard_cap: 4.0,
            pelvis_separation_compliance: 1e-3,
            max_pile_height_factor: 2.5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeathImpulseParams {
    pub unit_pos_world: [f32; 3],
    pub unit_facing_dir_world: [f32; 3],
    pub impact_origin_world: Option<[f32; 3]>,
    pub impact_speed: f32,
    pub from_behind: bool,
    pub is_explode: bool,
    pub object_index: u32,
    pub death_tick: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb2d {
    pub min_x: f32,
    pub max_x: f32,
    pub min_z: f32,
    pub max_z: f32,
}

impl Aabb2d {
    pub fn overlaps(&self, other: &Self) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_z <= other.max_z
            && self.max_z >= other.min_z
    }

    pub fn expanded(&self, pad: f32) -> Self {
        Self {
            min_x: self.min_x - pad,
            max_x: self.max_x + pad,
            min_z: self.min_z - pad,
            max_z: self.max_z + pad,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CorpseSphere {
    pub center: [f32; 3],
    pub radius: f32,
}

#[derive(Clone, Debug)]
struct CorpseGridEntry {
    aabb: Aabb2d,
    spheres: Vec<CorpseSphere>,
    cells: Vec<(i32, i32)>,
}

#[derive(Clone, Debug)]
pub struct SleepingCorpseGrid {
    cell_size: f32,
    entries: HashMap<CorpseId, CorpseGridEntry>,
    cells: HashMap<(i32, i32), Vec<CorpseId>>,
}

impl Default for SleepingCorpseGrid {
    fn default() -> Self {
        Self::new(DEFAULT_GRID_CELL_SIZE)
    }
}

impl SleepingCorpseGrid {
    pub fn new(cell_size: f32) -> Self {
        let cell_size = if cell_size.is_finite() && cell_size > 0.1 {
            cell_size
        } else {
            DEFAULT_GRID_CELL_SIZE
        };
        Self {
            cell_size,
            entries: HashMap::new(),
            cells: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.cells.clear();
    }

    pub fn contains(&self, id: CorpseId) -> bool {
        self.entries.contains_key(&id)
    }

    fn cell_coord(&self, v: f32) -> i32 {
        (v / self.cell_size).floor() as i32
    }

    pub fn insert(&mut self, id: CorpseId, aabb: Aabb2d, spheres: Vec<CorpseSphere>) {
        if self.entries.contains_key(&id) {
            self.remove_internal(id);
        }
        let cx0 = self.cell_coord(aabb.min_x);
        let cx1 = self.cell_coord(aabb.max_x);
        let cz0 = self.cell_coord(aabb.min_z);
        let cz1 = self.cell_coord(aabb.max_z);
        let mut cells = Vec::new();
        for cz in cz0..=cz1 {
            for cx in cx0..=cx1 {
                cells.push((cx, cz));
                self.cells.entry((cx, cz)).or_default().push(id);
            }
        }
        self.entries.insert(
            id,
            CorpseGridEntry {
                aabb,
                spheres,
                cells,
            },
        );
    }

    fn remove_internal(&mut self, id: CorpseId) -> Option<CorpseGridEntry> {
        let entry = self.entries.remove(&id)?;
        for cell in &entry.cells {
            if let Some(bucket) = self.cells.get_mut(cell) {
                bucket.retain(|&cid| cid != id);
                if bucket.is_empty() {
                    self.cells.remove(cell);
                }
            }
        }
        Some(entry)
    }

    pub fn remove(&mut self, id: CorpseId) -> Vec<CorpseId> {
        let Some(removed) = self.remove_internal(id) else {
            return Vec::new();
        };
        let mut overlapping = Vec::new();
        for cell in &removed.cells {
            if let Some(bucket) = self.cells.get(cell) {
                for &other_id in bucket {
                    if other_id != id
                        && !overlapping.contains(&other_id)
                        && let Some(other) = self.entries.get(&other_id)
                        && removed.aabb.overlaps(&other.aabb)
                    {
                        overlapping.push(other_id);
                    }
                }
            }
        }
        overlapping
    }

    pub fn query_in_radius(&self, origin: [f32; 3], radius: f32) -> Vec<CorpseId> {
        if radius <= 0.0 || !radius.is_finite() {
            return Vec::new();
        }
        let query_aabb = Aabb2d {
            min_x: origin[0] - radius,
            max_x: origin[0] + radius,
            min_z: origin[2] - radius,
            max_z: origin[2] + radius,
        };
        let cx0 = self.cell_coord(query_aabb.min_x);
        let cx1 = self.cell_coord(query_aabb.max_x);
        let cz0 = self.cell_coord(query_aabb.min_z);
        let cz1 = self.cell_coord(query_aabb.max_z);
        let mut hits = Vec::new();
        for cz in cz0..=cz1 {
            for cx in cx0..=cx1 {
                let Some(bucket) = self.cells.get(&(cx, cz)) else {
                    continue;
                };
                for &cid in bucket {
                    if hits.contains(&cid) {
                        continue;
                    }
                    let Some(entry) = self.entries.get(&cid) else {
                        continue;
                    };
                    if !query_aabb.overlaps(&entry.aabb) {
                        continue;
                    }
                    let in_sphere = entry.spheres.iter().any(|s| {
                        let limit = radius + s.radius;
                        vec3_len_sq(vec3_sub(s.center, origin)) <= limit * limit
                    });
                    if in_sphere {
                        hits.push(cid);
                    }
                }
            }
        }
        hits
    }

    pub fn query_spheres<F: FnMut(CorpseSphere)>(
        &self,
        x: f32,
        z: f32,
        radius: f32,
        exclude_id: Option<CorpseId>,
        mut f: F,
    ) {
        let query_aabb = Aabb2d {
            min_x: x - radius,
            max_x: x + radius,
            min_z: z - radius,
            max_z: z + radius,
        };
        let cx0 = self.cell_coord(query_aabb.min_x);
        let cx1 = self.cell_coord(query_aabb.max_x);
        let cz0 = self.cell_coord(query_aabb.min_z);
        let cz1 = self.cell_coord(query_aabb.max_z);

        if cx0 == cx1 && cz0 == cz1 {
            if let Some(bucket) = self.cells.get(&(cx0, cz0)) {
                for &cid in bucket {
                    if exclude_id == Some(cid) {
                        continue;
                    }
                    if let Some(entry) = self.entries.get(&cid)
                        && query_aabb.overlaps(&entry.aabb)
                    {
                        for &sphere in &entry.spheres {
                            f(sphere);
                        }
                    }
                }
            }
            return;
        }

        let mut seen = [0u64; 32];
        let mut seen_len = 0usize;
        for cz in cz0..=cz1 {
            for cx in cx0..=cx1 {
                let Some(bucket) = self.cells.get(&(cx, cz)) else {
                    continue;
                };
                for &cid in bucket {
                    if exclude_id == Some(cid) {
                        continue;
                    }
                    if seen[..seen_len].contains(&cid) {
                        continue;
                    }
                    if seen_len < seen.len() {
                        seen[seen_len] = cid;
                        seen_len += 1;
                    }
                    if let Some(entry) = self.entries.get(&cid)
                        && query_aabb.overlaps(&entry.aabb)
                    {
                        for &sphere in &entry.spheres {
                            f(sphere);
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct AttachmentDef {
    pub bone_index: usize,
    pub bone_name: String,
    pub parent_bone: Option<usize>,
    pub local_offset_yup: [f32; 3],
    pub local_rot_yup: [f32; 4],
    pub skmd_tag: Option<FourCC>,
    pub lpgr_tag: Option<FourCC>,
    pub loli_tag: Option<FourCC>,
    pub flags: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct RigidChildDef {
    pub bone_index: usize,
    pub parent_bone: usize,
    pub local_offset_yup: [f32; 3],
    pub local_rot_yup: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoneRole {
    Body(usize),
    RigidChild(usize),
    Attachment(usize),
}

#[derive(Clone, Debug)]
pub struct RigidBodyDef {
    pub bone_index: usize,
    pub parent_body: Option<usize>,
    pub primary_child: Option<usize>,
    pub bind_center_yup: [f32; 3],
    pub bind_rot_yup: [f32; 4],
    pub body_to_bone_pos: [f32; 3],
    pub body_to_bone_rot: [f32; 4],
    pub mass: f32,
    pub inv_mass: f32,
    pub inv_inertia_local: [f32; 3],
    pub half_length: f32,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum JointKind {
    Hinge {
        axis_a_local: [f32; 3],
        axis_b_local: [f32; 3],
        ref_a_local: [f32; 3],
        ref_b_local: [f32; 3],
        min_angle: f32,
        max_angle: f32,
    },
    SwingTwist {
        q_rest: [f32; 4],
        max_swing: f32,
        max_twist: f32,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct JointDef {
    pub parent: usize,
    pub child: usize,
    pub anchor_a_local: [f32; 3],
    pub anchor_b_local: [f32; 3],
    pub kind: JointKind,
    pub angular_damping: f32,
}

#[derive(Clone, Debug)]
pub struct RagdollRig {
    pub bone_count: usize,
    pub part_scale: f32,
    pub approx_height: f32,
    pub bone_names: Vec<String>,
    pub bone_roles: Vec<BoneRole>,
    pub bind_pos_yup: Vec<[f32; 3]>,
    pub bind_rot_yup: Vec<[f32; 4]>,
    pub bodies: Vec<RigidBodyDef>,
    pub joints: Vec<JointDef>,
    pub rigid_children: Vec<RigidChildDef>,
    pub attachments: Vec<AttachmentDef>,
    pub core_bodies: Vec<usize>,
}

impl RagdollRig {
    pub fn from_part(part: &SkmdPart) -> Option<Self> {
        let bone_count = part.bones.len();
        if bone_count == 0 {
            return None;
        }
        let part_scale = if part.scale.is_finite() && part.scale > 0.0 {
            part.scale
        } else {
            1.0
        };

        let mut bind_world_zup = vec![MAT4_IDENTITY; bone_count];
        for (i, bone) in part.bones.iter().enumerate() {
            let local = mat4_from_unit_quat_translation(
                quat_normalize(bone.bind_rotation),
                bone.bind_position,
            );
            bind_world_zup[i] = if bone.parent_index >= 0 && (bone.parent_index as usize) < i {
                mat4_mul(bind_world_zup[bone.parent_index as usize], local)
            } else {
                local
            };
        }

        let mut bind_pos_yup = Vec::with_capacity(bone_count);
        let mut bind_rot_yup = Vec::with_capacity(bone_count);
        let mut bone_names = Vec::with_capacity(bone_count);
        for (i, bone) in part.bones.iter().enumerate() {
            let (p, q) = bone_zup_to_yup(bind_world_zup[i], part_scale);
            bind_pos_yup.push(p);
            bind_rot_yup.push(q);
            bone_names.push(bone.name.clone());
        }

        let mut bone_child_count = vec![0usize; bone_count];
        for (i, bone) in part.bones.iter().enumerate() {
            if bone.parent_index >= 0 && (bone.parent_index as usize) < i {
                bone_child_count[bone.parent_index as usize] += 1;
            }
        }

        let mut bone_roles = Vec::with_capacity(bone_count);
        let mut sim_ancestor: Vec<Option<usize>> = vec![None; bone_count];
        let mut body_bones: Vec<(usize, Option<usize>)> = Vec::new();
        let mut rigid_children: Vec<RigidChildDef> = Vec::new();
        let mut attachments: Vec<AttachmentDef> = Vec::new();

        for (i, bone) in part.bones.iter().enumerate() {
            let parent_bone = if bone.parent_index >= 0 && (bone.parent_index as usize) < i {
                Some(bone.parent_index as usize)
            } else {
                None
            };
            let (local_offset_yup, local_rot_yup) = if let Some(pb) = parent_bone {
                let inv_p = quat_conj(bind_rot_yup[pb]);
                let offset = quat_rotate_vec3(inv_p, vec3_sub(bind_pos_yup[i], bind_pos_yup[pb]));
                let rot = quat_normalize(quat_mul(inv_p, bind_rot_yup[i]));
                (offset, rot)
            } else {
                (bind_pos_yup[i], bind_rot_yup[i])
            };

            let is_leaf = bone_child_count[i] == 0;
            let parent_is_attachment =
                parent_bone.is_some_and(|pb| matches!(bone_roles[pb], BoneRole::Attachment(_)));
            let has_attachment_payload = (bone.flags & SkmdBone::FLAG_ATTACHMENT) != 0
                || bone.skmd_tag.is_some()
                || parent_is_attachment;

            if has_attachment_payload {
                let att_idx = attachments.len();
                attachments.push(AttachmentDef {
                    bone_index: i,
                    bone_name: bone.name.clone(),
                    parent_bone,
                    local_offset_yup,
                    local_rot_yup,
                    skmd_tag: bone.skmd_tag,
                    lpgr_tag: bone.lpgr_tag,
                    loli_tag: bone.loli_tag,
                    flags: bone.flags,
                });
                // Non-leaf structural bones carrying gear (shield on forearm, quiver on spine)
                // remain rigid bodies while leaf attachment sockets stay excluded from the solver.
                if is_leaf || parent_is_attachment {
                    bone_roles.push(BoneRole::Attachment(att_idx));
                    sim_ancestor[i] = parent_bone.and_then(|pb| sim_ancestor[pb]);
                    continue;
                }
            }

            if is_leaf && i > 0 && is_origin_helper_bone(&bone.name) {
                let anchor_bone = parent_bone.unwrap_or(0);
                let inv_p = quat_conj(bind_rot_yup[anchor_bone]);
                let offset =
                    quat_rotate_vec3(inv_p, vec3_sub(bind_pos_yup[i], bind_pos_yup[anchor_bone]));
                let rot = quat_normalize(quat_mul(inv_p, bind_rot_yup[i]));
                let rc_idx = rigid_children.len();
                rigid_children.push(RigidChildDef {
                    bone_index: i,
                    parent_bone: anchor_bone,
                    local_offset_yup: offset,
                    local_rot_yup: rot,
                });
                bone_roles.push(BoneRole::RigidChild(rc_idx));
                sim_ancestor[i] = sim_ancestor[anchor_bone];
                continue;
            }

            let parent_body = parent_bone.and_then(|pb| sim_ancestor[pb]);
            if let Some(pb_idx) = parent_body
                && let Some(pb) = parent_bone
            {
                let p_bone = body_bones[pb_idx].0;
                let dist = vec3_len(vec3_sub(bind_pos_yup[i], bind_pos_yup[p_bone]));
                let is_tiny_leaf = is_leaf && dist < 0.06 && !is_head_bone_name(&bone.name);
                let is_digit = i > 0 && is_distal_digit_bone(&bone.name);
                if dist < 1e-3 || is_tiny_leaf || is_digit {
                    let rc_idx = rigid_children.len();
                    rigid_children.push(RigidChildDef {
                        bone_index: i,
                        parent_bone: pb,
                        local_offset_yup,
                        local_rot_yup,
                    });
                    bone_roles.push(BoneRole::RigidChild(rc_idx));
                    sim_ancestor[i] = Some(pb_idx);
                    continue;
                }
            }

            let b_idx = body_bones.len();
            body_bones.push((i, parent_body));
            bone_roles.push(BoneRole::Body(b_idx));
            sim_ancestor[i] = Some(b_idx);
        }

        if body_bones.is_empty() {
            return None;
        }

        let b_count = body_bones.len();
        let mut children_of: Vec<Vec<usize>> = vec![Vec::new(); b_count];
        for (b_idx, &(_, parent_body)) in body_bones.iter().enumerate() {
            if let Some(pb) = parent_body {
                children_of[pb].push(b_idx);
            }
        }

        let mut subtree_size = vec![1usize; b_count];
        for b_idx in (0..b_count).rev() {
            if let Some(pb) = body_bones[b_idx].1 {
                subtree_size[pb] += subtree_size[b_idx];
            }
        }

        let (min_y, max_y) = body_bones.iter().fold(
            (f32::INFINITY, f32::NEG_INFINITY),
            |(lo, hi), &(bone_idx, _)| {
                let y = bind_pos_yup[bone_idx][1];
                (lo.min(y), hi.max(y))
            },
        );
        let approx_height = (max_y - min_y).clamp(0.5, 4.0);

        let mut bodies: Vec<RigidBodyDef> = Vec::with_capacity(b_count);
        let mut segment_dirs: Vec<[f32; 3]> = Vec::with_capacity(b_count);

        for b_idx in 0..b_count {
            let (bone_idx, parent_body) = body_bones[b_idx];
            let children = &children_of[b_idx];
            let child_count = children.len();
            let is_root = b_idx == 0 || parent_body.is_none();
            let name = &bone_names[bone_idx];

            let primary_child = if !children.is_empty() {
                Some(
                    *children
                        .iter()
                        .max_by(|&&a, &&b| {
                            let a_trunk = is_trunk_bone_name(&bone_names[body_bones[a].0]) as usize;
                            let b_trunk = is_trunk_bone_name(&bone_names[body_bones[b].0]) as usize;
                            a_trunk
                                .cmp(&b_trunk)
                                .then_with(|| subtree_size[a].cmp(&subtree_size[b]))
                                .then_with(|| {
                                    let la = vec3_len(vec3_sub(
                                        bind_pos_yup[body_bones[a].0],
                                        bind_pos_yup[bone_idx],
                                    ));
                                    let lb = vec3_len(vec3_sub(
                                        bind_pos_yup[body_bones[b].0],
                                        bind_pos_yup[bone_idx],
                                    ));
                                    la.total_cmp(&lb)
                                })
                        })
                        .unwrap(),
                )
            } else {
                None
            };

            let p_start = bind_pos_yup[bone_idx];
            let p_end = if let Some(pc) = primary_child {
                bind_pos_yup[body_bones[pc].0]
            } else {
                let mut best_rc: Option<([f32; 3], f32)> = None;
                for rc in &rigid_children {
                    if sim_ancestor[rc.bone_index] == Some(b_idx)
                        && !is_origin_helper_bone(&bone_names[rc.bone_index])
                    {
                        let d = vec3_len(vec3_sub(bind_pos_yup[rc.bone_index], p_start));
                        if d > 0.02 && best_rc.is_none_or(|(_, bd)| d > bd) {
                            best_rc = Some((bind_pos_yup[rc.bone_index], d));
                        }
                    }
                }
                if let Some((rc_pos, rc_dist)) = best_rc {
                    let dir = vec3_scale(vec3_sub(rc_pos, p_start), 1.0 / rc_dist);
                    let clamped_len = rc_dist.clamp(0.06, 0.22);
                    vec3_add(p_start, vec3_scale(dir, clamped_len))
                } else if let Some(pb) = parent_body {
                    let p_parent = bind_pos_yup[body_bones[pb].0];
                    let incoming = vec3_sub(p_start, p_parent);
                    let in_len = vec3_len(incoming);
                    let dir = if in_len > 1e-4 {
                        vec3_scale(incoming, 1.0 / in_len)
                    } else {
                        [0.0, 1.0, 0.0]
                    };
                    let extent = if is_head_bone_name(name) {
                        (approx_height * 0.14).clamp(0.10, 0.24)
                    } else {
                        (in_len * 0.45).clamp(0.06, 0.16)
                    };
                    vec3_add(p_start, vec3_scale(dir, extent))
                } else {
                    vec3_add(p_start, [0.0, 0.15, 0.0])
                }
            };

            let seg = vec3_sub(p_end, p_start);
            let seg_len = vec3_len(seg);
            let axis_y = if seg_len > 1e-5 {
                vec3_scale(seg, 1.0 / seg_len)
            } else {
                [0.0, 1.0, 0.0]
            };
            segment_dirs.push(axis_y);

            let bind_center_yup = vec3_scale(vec3_add(p_start, p_end), 0.5);
            let half_length = (0.5 * seg_len).max(0.015);
            let bind_rot_body = build_capsule_bind_rot(axis_y, bind_rot_yup[bone_idx]);
            let inv_body_rot = quat_conj(bind_rot_body);
            let body_to_bone_pos =
                quat_rotate_vec3(inv_body_rot, vec3_sub(p_start, bind_center_yup));
            let body_to_bone_rot = quat_normalize(quat_mul(inv_body_rot, bind_rot_yup[bone_idx]));

            let mass = if is_root {
                2.5
            } else if is_secondary_appendage_name(name) {
                0.25
            } else if is_trunk_bone_name(name) || child_count >= 2 {
                if is_head_bone_name(name) {
                    0.9
                } else if is_neck_bone_name(name) {
                    1.2
                } else {
                    1.5
                }
            } else if is_clavicle_bone_name(name) || is_calf_or_forearm_name(name) {
                0.8
            } else if child_count == 1 {
                1.0
            } else if is_head_bone_name(name) {
                0.9
            } else {
                0.55
            };

            let mut radius = (0.24 * seg_len).clamp(0.045, 0.18);
            if is_root || (is_trunk_bone_name(name) && !is_head_bone_name(name)) || child_count >= 2
            {
                radius = radius.max(0.11);
            } else if is_head_bone_name(name) {
                radius = radius.max(0.09);
            }

            let inv_inertia_local = capsule_inv_inertia_local(mass, half_length, radius);

            bodies.push(RigidBodyDef {
                bone_index: bone_idx,
                parent_body,
                primary_child,
                bind_center_yup,
                bind_rot_yup: bind_rot_body,
                body_to_bone_pos,
                body_to_bone_rot,
                mass,
                inv_mass: 1.0 / mass,
                inv_inertia_local,
                half_length,
                radius,
            });
        }

        let spine_joint_count = bodies
            .iter()
            .enumerate()
            .filter(|&(b_idx, b)| {
                b.parent_body.is_some()
                    && is_spine_segment_name(&bone_names[b.bone_index])
                    && !is_head_bone_name(&bone_names[b.bone_index])
                    && (!is_neck_bone_name(&bone_names[b.bone_index])
                        || children_of[b_idx].len() >= 2)
            })
            .count();

        let has_named_hinges = bodies.iter().any(|b| {
            let n = &bone_names[b.bone_index];
            is_knee_bone_name(n) || is_elbow_bone_name(n)
        });

        let mut joints = Vec::with_capacity(b_count.saturating_sub(1));
        for b_idx in 0..b_count {
            let parent_idx = if let Some(pb) = bodies[b_idx].parent_body {
                pb
            } else if b_idx > 0 {
                0
            } else {
                continue;
            };

            let child_bone = bodies[b_idx].bone_index;
            let anchor_world = bind_pos_yup[child_bone];
            let body_a = &bodies[parent_idx];
            let body_b = &bodies[b_idx];
            let anchor_a_local = quat_rotate_vec3(
                quat_conj(body_a.bind_rot_yup),
                vec3_sub(anchor_world, body_a.bind_center_yup),
            );
            let anchor_b_local = quat_rotate_vec3(
                quat_conj(body_b.bind_rot_yup),
                vec3_sub(anchor_world, body_b.bind_center_yup),
            );

            let (kind, angular_damping) = classify_joint(
                parent_idx,
                b_idx,
                &bodies,
                &bone_names,
                &children_of,
                &segment_dirs,
                spine_joint_count,
                has_named_hinges,
            );

            joints.push(JointDef {
                parent: parent_idx,
                child: b_idx,
                anchor_a_local,
                anchor_b_local,
                kind,
                angular_damping,
            });
        }

        let mut core_candidates: Vec<(usize, u8, f32)> = (0..b_count)
            .map(|b_idx| {
                let name = &bone_names[bodies[b_idx].bone_index];
                let priority = if b_idx == 0 {
                    3
                } else if is_trunk_bone_name(name) || children_of[b_idx].len() >= 2 {
                    2
                } else {
                    1
                };
                (b_idx, priority, bodies[b_idx].mass)
            })
            .collect();
        core_candidates.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.total_cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        let core_bodies: Vec<usize> = core_candidates
            .into_iter()
            .take(MAX_CORE_SPHERES)
            .map(|(idx, _, _)| idx)
            .collect();

        Some(Self {
            bone_count,
            part_scale,
            approx_height,
            bone_names,
            bone_roles,
            bind_pos_yup,
            bind_rot_yup,
            bodies,
            joints,
            rigid_children,
            attachments,
            core_bodies,
        })
    }
}

fn build_capsule_bind_rot(axis_y: [f32; 3], hint_rot: [f32; 4]) -> [f32; 4] {
    let hint_x = quat_rotate_vec3(hint_rot, [1.0, 0.0, 0.0]);
    let proj_x = vec3_sub(hint_x, vec3_scale(axis_y, vec3_dot(hint_x, axis_y)));
    let axis_x = if vec3_len_sq(proj_x) > 1e-4 {
        vec3_normalize(proj_x)
    } else {
        any_orthogonal_unit(axis_y)
    };
    let axis_z = vec3_normalize(vec3_cross(axis_x, axis_y));
    let axis_x = vec3_normalize(vec3_cross(axis_y, axis_z));
    quat_from_mat3(axis_x, axis_y, axis_z)
}

fn capsule_inv_inertia_local(mass: f32, half_length: f32, radius: f32) -> [f32; 3] {
    let l = 2.0 * half_length;
    let r = radius.max(0.02);
    let m_c = mass * (l / (l + (4.0 / 3.0) * r));
    let m_s = mass - m_c;
    let i_xz_raw =
        m_c * (l * l / 12.0 + r * r * 0.25) + m_s * (0.4 * r * r + 0.25 * l * l + 0.375 * l * r);
    let i_y_raw = 0.5 * m_c * r * r + 0.4 * m_s * r * r;
    // Floor axial and transverse inertia so narrow limbs never spin-explode under tangential contact impulses.
    let i_min = 0.015 * mass * (r * r).max(0.01);
    let i_xz = i_xz_raw.max(i_min);
    let i_y = i_y_raw.max(i_min).max(0.35 * i_xz);
    [1.0 / i_xz, 1.0 / i_y, 1.0 / i_xz]
}

#[allow(clippy::too_many_arguments)]
fn classify_joint(
    parent_idx: usize,
    child_idx: usize,
    bodies: &[RigidBodyDef],
    bone_names: &[String],
    children_of: &[Vec<usize>],
    segment_dirs: &[[f32; 3]],
    spine_joint_count: usize,
    has_named_hinges: bool,
) -> (JointKind, f32) {
    let body_a = &bodies[parent_idx];
    let body_b = &bodies[child_idx];
    let child_name = &bone_names[body_b.bone_index];
    let parent_name = &bone_names[body_a.bone_index];

    let is_knee = is_knee_bone_name(child_name);
    let is_elbow = is_elbow_bone_name(child_name);

    let v_a = segment_dirs[parent_idx];
    let v_b = segment_dirs[child_idx];
    let cross_ab = vec3_cross(v_a, v_b);
    let sin_bend = vec3_len(cross_ab);
    let bind_angle = vec3_dot(v_a, v_b).clamp(-1.0, 1.0).acos();

    let is_unbranched_limb_mid = !has_named_hinges
        && !is_knee
        && !is_elbow
        && body_a.parent_body.is_some()
        && children_of[parent_idx].len() == 1
        && children_of[child_idx].len() <= 1
        && !is_trunk_bone_name(parent_name)
        && !is_trunk_bone_name(child_name)
        && !is_clavicle_bone_name(parent_name)
        && !is_clavicle_bone_name(child_name)
        && !is_hand_or_foot_name(child_name)
        && !is_tail_or_hair_name(child_name)
        && !is_tail_or_hair_name(parent_name)
        && sin_bend > 0.08
        && bind_angle < 135.0f32.to_radians();

    if is_knee || is_elbow || is_unbranched_limb_mid {
        let fallback_axis = if is_knee {
            let f = vec3_cross(v_a, [0.0, 0.0, -1.0]);
            if vec3_len_sq(f) > 1e-4 {
                vec3_normalize(f)
            } else {
                [1.0, 0.0, 0.0]
            }
        } else if is_elbow {
            let f = vec3_cross(v_a, [0.0, 0.0, 1.0]);
            if vec3_len_sq(f) > 1e-4 {
                vec3_normalize(f)
            } else {
                [-1.0, 0.0, 0.0]
            }
        } else {
            vec3_scale(cross_ab, 1.0 / sin_bend.max(1e-5))
        };

        let hinge_world = if sin_bend > 0.05 {
            let raw = vec3_scale(cross_ab, 1.0 / sin_bend);
            if (is_knee || is_elbow) && vec3_dot(raw, fallback_axis) <= 0.0 {
                fallback_axis
            } else {
                raw
            }
        } else {
            fallback_axis
        };

        let ref_a_w = project_perp_unit(v_a, hinge_world);
        let ref_b_w = project_perp_unit(v_b, hinge_world);
        let inv_a = quat_conj(body_a.bind_rot_yup);
        let inv_b = quat_conj(body_b.bind_rot_yup);
        let axis_a_local = vec3_normalize(quat_rotate_vec3(inv_a, hinge_world));
        let axis_b_local = vec3_normalize(quat_rotate_vec3(inv_b, hinge_world));
        let ref_a_local = vec3_normalize(quat_rotate_vec3(inv_a, ref_a_w));
        let ref_b_local = vec3_normalize(quat_rotate_vec3(inv_b, ref_b_w));

        let (min_angle, max_angle) = if is_knee {
            (-5.0f32.to_radians(), 115.0f32.to_radians())
        } else if is_elbow {
            (-5.0f32.to_radians(), 120.0f32.to_radians())
        } else {
            (-5.0f32.to_radians(), 110.0f32.to_radians())
        };

        let damping = if is_knee || is_elbow { 16.0 } else { 24.0 };
        return (
            JointKind::Hinge {
                axis_a_local,
                axis_b_local,
                ref_a_local,
                ref_b_local,
                min_angle,
                max_angle,
            },
            damping,
        );
    }

    let q_rest = quat_normalize(quat_mul(
        quat_conj(body_a.bind_rot_yup),
        body_b.bind_rot_yup,
    ));

    let (max_swing_deg, max_twist_deg, damping): (f32, f32, f32) = if is_head_bone_name(child_name)
    {
        (32.0, 28.0, 18.0)
    } else if is_neck_bone_name(child_name) {
        if children_of[child_idx].len() >= 2 {
            if spine_joint_count >= 3 {
                (14.0, 10.0, 26.0)
            } else {
                (20.0, 15.0, 26.0)
            }
        } else {
            (32.0, 28.0, 18.0)
        }
    } else if is_spine_segment_name(child_name) {
        if spine_joint_count >= 3 {
            (14.0, 10.0, 26.0)
        } else {
            (20.0, 15.0, 26.0)
        }
    } else if is_clavicle_bone_name(child_name) {
        (12.0, 10.0, 24.0)
    } else if is_hip_bone_name(child_name) {
        (55.0, 20.0, 18.0)
    } else if is_shoulder_bone_name(child_name) {
        (70.0, 30.0, 14.0)
    } else if is_hand_or_foot_name(child_name) {
        (28.0, 15.0, 20.0)
    } else if is_secondary_appendage_name(child_name) {
        (28.0, 15.0, 26.0)
    } else {
        (45.0, 22.0, 24.0)
    };

    (
        JointKind::SwingTwist {
            q_rest,
            max_swing: max_swing_deg.to_radians(),
            max_twist: max_twist_deg.to_radians(),
        },
        damping,
    )
}

#[derive(Clone, Copy, Debug)]
struct ModelTransform {
    translation: [f32; 3],
    rotation: [f32; 4],
    scale: f32,
}

impl ModelTransform {
    fn from_matrix(m: Mat4Cols) -> Self {
        let translation = [m[3][0], m[3][1], m[3][2]];
        let raw_c0 = [m[0][0], m[0][1], m[0][2]];
        let raw_c1 = [m[1][0], m[1][1], m[1][2]];
        let raw_c2 = [m[2][0], m[2][1], m[2][2]];
        let scale_raw = vec3_len(raw_c0);
        let scale = if scale_raw.is_finite() && scale_raw > 1e-6 {
            scale_raw
        } else {
            1.0
        };
        let (c0, c1, c2) = orthonormalize_basis(raw_c0, raw_c1, raw_c2);
        let rotation = quat_from_mat3(c0, c1, c2);
        Self {
            translation,
            rotation,
            scale,
        }
    }

    fn local_to_world_pos(&self, p: [f32; 3]) -> [f32; 3] {
        vec3_add(
            self.translation,
            vec3_scale(quat_rotate_vec3(self.rotation, p), self.scale),
        )
    }

    fn world_to_local_pos(&self, p: [f32; 3]) -> [f32; 3] {
        vec3_scale(
            quat_rotate_vec3(quat_conj(self.rotation), vec3_sub(p, self.translation)),
            1.0 / self.scale,
        )
    }

    fn local_to_world_rot(&self, q: [f32; 4]) -> [f32; 4] {
        quat_normalize(quat_mul(self.rotation, q))
    }

    fn world_to_local_rot(&self, q: [f32; 4]) -> [f32; 4] {
        quat_normalize(quat_mul(quat_conj(self.rotation), q))
    }
}

#[derive(Clone, Copy, Debug)]
struct BodyContact {
    body_idx: usize,
    r_c: [f32; 3],
    normal: [f32; 3],
    lambda_n: f32,
    mu: f32,
    restitution: f32,
}

#[derive(Clone, Debug)]
pub struct RagdollInstance {
    model_transform: ModelTransform,
    anchor_xz: [f32; 2],
    x: Vec<[f32; 3]>,
    x_prev: Vec<[f32; 3]>,
    x_frame_start: Vec<[f32; 3]>,
    q: Vec<[f32; 4]>,
    q_prev: Vec<[f32; 4]>,
    q_frame_start: Vec<[f32; 4]>,
    v: Vec<[f32; 3]>,
    v_pre: Vec<[f32; 3]>,
    omega: Vec<[f32; 3]>,
    omega_pre: Vec<[f32; 3]>,
    inv_mass: Vec<f32>,
    inv_inertia_local: Vec<[f32; 3]>,
    half_length: Vec<f32>,
    radius: Vec<f32>,
    body_had_contact: Vec<bool>,
    body_contact_n: Vec<[f32; 3]>,
    body_contact_mu: Vec<f32>,
    active_contacts: Vec<BodyContact>,
    anim_pos_scratch: Vec<[f32; 3]>,
    anim_rot_scratch: Vec<[f32; 4]>,
    world_bone_pos_scratch: Vec<[f32; 3]>,
    world_bone_rot_scratch: Vec<[f32; 4]>,
    cached_bones_zup: Vec<Mat4Cols>,
    active_scale: f32,
    elapsed: f32,
    active_time: f32,
    quiet_time: f32,
    accumulator: f32,
    sleeping: bool,
    body_submerged: Vec<bool>,
    submerged_initialized: bool,
    splash_cooldown: f32,
    pending_water_entries: Vec<WaterEntryEvent>,
}

impl RagdollInstance {
    pub fn spawn(
        rig: &RagdollRig,
        bones_zup: &[Mat4Cols],
        model_matrix: Mat4Cols,
        impulse: &DeathImpulseParams,
    ) -> Self {
        let model_transform = ModelTransform::from_matrix(model_matrix);
        let scale = model_transform.scale;
        let inv_scale_sq = 1.0 / (scale * scale).max(1e-4);
        let b_count = rig.bodies.len();

        let mut x = Vec::with_capacity(b_count);
        let mut q = Vec::with_capacity(b_count);
        let mut inv_mass = Vec::with_capacity(b_count);
        let mut inv_inertia_local = Vec::with_capacity(b_count);
        let mut half_length = Vec::with_capacity(b_count);
        let mut radius = Vec::with_capacity(b_count);

        for b_def in &rig.bodies {
            let (local_bone_pos, local_bone_rot) =
                if let Some(&bone_m) = bones_zup.get(b_def.bone_index) {
                    bone_zup_to_yup(bone_m, rig.part_scale)
                } else {
                    (
                        rig.bind_pos_yup[b_def.bone_index],
                        rig.bind_rot_yup[b_def.bone_index],
                    )
                };
            let bone_pos_w = model_transform.local_to_world_pos(local_bone_pos);
            let bone_rot_w = model_transform.local_to_world_rot(local_bone_rot);
            let q_body = quat_normalize(quat_mul(bone_rot_w, quat_conj(b_def.body_to_bone_rot)));
            let x_body = vec3_sub(
                bone_pos_w,
                quat_rotate_vec3(q_body, vec3_scale(b_def.body_to_bone_pos, scale)),
            );

            x.push(x_body);
            q.push(q_body);
            inv_mass.push(b_def.inv_mass);
            inv_inertia_local.push([
                b_def.inv_inertia_local[0] * inv_scale_sq,
                b_def.inv_inertia_local[1] * inv_scale_sq,
                b_def.inv_inertia_local[2] * inv_scale_sq,
            ]);
            half_length.push(b_def.half_length * scale);
            radius.push(b_def.radius * scale);
        }

        let mut v = vec![[0.0f32; 3]; b_count];
        let mut omega = vec![[0.0f32; 3]; b_count];
        apply_death_impulse(&mut v, &mut omega, &x, rig, impulse);

        let anchor_xz = [
            model_transform.translation[0],
            model_transform.translation[2],
        ];
        let mut world_bone_pos_scratch = vec![[0.0f32; 3]; rig.bone_count];
        let mut world_bone_rot_scratch = vec![QUAT_IDENTITY; rig.bone_count];
        for b in 0..rig.bone_count {
            let (lp, lr) = if let Some(&bone_m) = bones_zup.get(b) {
                bone_zup_to_yup(bone_m, rig.part_scale)
            } else {
                (rig.bind_pos_yup[b], rig.bind_rot_yup[b])
            };
            world_bone_pos_scratch[b] = model_transform.local_to_world_pos(lp);
            world_bone_rot_scratch[b] = model_transform.local_to_world_rot(lr);
        }

        let mut inst = Self {
            model_transform,
            anchor_xz,
            x_prev: x.clone(),
            x_frame_start: x.clone(),
            x,
            q_prev: q.clone(),
            q_frame_start: q.clone(),
            q,
            v_pre: v.clone(),
            v,
            omega_pre: omega.clone(),
            omega,
            inv_mass,
            inv_inertia_local,
            half_length,
            radius,
            body_had_contact: vec![false; b_count],
            body_contact_n: vec![[0.0, 1.0, 0.0]; b_count],
            body_contact_mu: vec![0.85; b_count],
            active_contacts: Vec::with_capacity(b_count * 3),
            anim_pos_scratch: vec![[0.0; 3]; b_count],
            anim_rot_scratch: vec![QUAT_IDENTITY; b_count],
            world_bone_pos_scratch,
            world_bone_rot_scratch,
            cached_bones_zup: vec![MAT4_IDENTITY; rig.bone_count],
            active_scale: if impulse.is_explode { 0.20 } else { 1.0 },
            elapsed: 0.0,
            active_time: 0.0,
            quiet_time: 0.0,
            accumulator: 0.0,
            sleeping: false,
            body_submerged: vec![false; b_count],
            submerged_initialized: false,
            splash_cooldown: 0.0,
            pending_water_entries: Vec::new(),
        };
        inst.bake_bones_zup(rig);
        inst
    }

    pub fn is_sleeping(&self) -> bool {
        self.sleeping
    }

    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    pub fn cached_bones_zup(&self) -> &[Mat4Cols] {
        &self.cached_bones_zup
    }

    pub fn body_positions(&self) -> &[[f32; 3]] {
        &self.x
    }

    pub fn body_orientations(&self) -> &[[f32; 4]] {
        &self.q
    }

    pub fn body_velocities(&self) -> &[[f32; 3]] {
        &self.v
    }

    pub fn body_angular_velocities(&self) -> &[[f32; 3]] {
        &self.omega
    }

    pub fn add_body_velocity(&mut self, body_idx: usize, dv: [f32; 3], domega: [f32; 3]) {
        if let (Some(v), Some(w)) = (self.v.get_mut(body_idx), self.omega.get_mut(body_idx)) {
            *v = clamp_velocity(vec3_add(*v, dv));
            *w = clamp_body_omega(vec3_add(*w, domega));
        }
    }

    pub fn root_pos_world(&self) -> [f32; 3] {
        self.x
            .first()
            .copied()
            .unwrap_or(self.model_transform.translation)
    }

    pub fn anchor_xz(&self) -> [f32; 2] {
        self.anchor_xz
    }

    pub fn drain_water_entries(&mut self) -> Vec<WaterEntryEvent> {
        std::mem::take(&mut self.pending_water_entries)
    }

    pub fn aabb_2d(&self) -> Aabb2d {
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        for i in 0..self.x.len() {
            let p = self.x[i];
            let r = self.radius[i];
            let hl = self.half_length[i];
            let axis = quat_rotate_vec3(self.q[i], [0.0, hl, 0.0]);
            let ex = axis[0].abs() + r;
            let ez = axis[2].abs() + r;
            min_x = min_x.min(p[0] - ex);
            max_x = max_x.max(p[0] + ex);
            min_z = min_z.min(p[2] - ez);
            max_z = max_z.max(p[2] + ez);
        }
        if !min_x.is_finite() {
            return Aabb2d {
                min_x: self.anchor_xz[0],
                max_x: self.anchor_xz[0],
                min_z: self.anchor_xz[1],
                max_z: self.anchor_xz[1],
            };
        }
        Aabb2d {
            min_x,
            max_x,
            min_z,
            max_z,
        }
    }

    pub fn core_spheres(&self, rig: &RagdollRig) -> Vec<CorpseSphere> {
        let scale = self.model_transform.scale;
        rig.core_bodies
            .iter()
            .filter_map(|&b_idx| {
                let center = *self.x.get(b_idx)?;
                let base_r = *self.radius.get(b_idx)?;
                let radius = (base_r * 1.45).max(0.18 * scale).min(0.26 * scale);
                Some(CorpseSphere { center, radius })
            })
            .collect()
    }

    pub fn bone_world_transform(
        &self,
        rig: &RagdollRig,
        bone_index: usize,
    ) -> Option<([f32; 3], [f32; 4])> {
        if bone_index >= rig.bone_count {
            return None;
        }
        Some((
            self.world_bone_pos_scratch[bone_index],
            self.world_bone_rot_scratch[bone_index],
        ))
    }

    pub fn bone_velocity_world(&self, rig: &RagdollRig, bone_index: usize) -> [f32; 3] {
        let Some(&role) = rig.bone_roles.get(bone_index) else {
            return [0.0; 3];
        };
        let point = self
            .world_bone_pos_scratch
            .get(bone_index)
            .copied()
            .unwrap_or([0.0; 3]);
        match role {
            BoneRole::Body(b_idx) => self.point_velocity_world(b_idx, point),
            BoneRole::RigidChild(rc_idx) => self
                .owning_body_index(rig, rig.rigid_children[rc_idx].parent_bone)
                .map_or([0.0; 3], |b_idx| self.point_velocity_world(b_idx, point)),
            BoneRole::Attachment(att_idx) => rig.attachments[att_idx]
                .parent_bone
                .and_then(|pb| self.owning_body_index(rig, pb))
                .map_or([0.0; 3], |b_idx| self.point_velocity_world(b_idx, point)),
        }
    }

    fn owning_body_index(&self, rig: &RagdollRig, mut bone_index: usize) -> Option<usize> {
        for _ in 0..rig.bone_count {
            match *rig.bone_roles.get(bone_index)? {
                BoneRole::Body(b_idx) => return Some(b_idx),
                BoneRole::RigidChild(rc_idx) => bone_index = rig.rigid_children[rc_idx].parent_bone,
                BoneRole::Attachment(att_idx) => {
                    bone_index = rig.attachments[att_idx].parent_bone?
                }
            }
        }
        None
    }

    fn point_velocity_world(&self, body_idx: usize, point_world: [f32; 3]) -> [f32; 3] {
        let Some(&v) = self.v.get(body_idx) else {
            return [0.0; 3];
        };
        let omega = self.omega[body_idx];
        let r = vec3_sub(point_world, self.x[body_idx]);
        vec3_add(v, vec3_cross(omega, r))
    }

    pub fn wake(
        &mut self,
        corpse_grid: &mut SleepingCorpseGrid,
        corpse_id: CorpseId,
    ) -> Vec<CorpseId> {
        self.sleeping = false;
        self.quiet_time = 0.0;
        self.active_time = 0.0;
        self.accumulator = 0.0;
        corpse_grid.remove(corpse_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_blast_impulse(
        &mut self,
        origin_world: [f32; 3],
        max_radius: f32,
        strength: f32,
        seed_tick: u32,
        object_index: u32,
        corpse_grid: &mut SleepingCorpseGrid,
        corpse_id: CorpseId,
    ) -> Option<Vec<CorpseId>> {
        if max_radius <= 1e-4 || strength <= 0.0 || !max_radius.is_finite() || !strength.is_finite()
        {
            return None;
        }
        let root = self.root_pos_world();
        let root_dist = vec3_len(vec3_sub(root, origin_world));
        if root_dist >= max_radius {
            return None;
        }
        let woken_neighbors = self.wake(corpse_grid, corpse_id);
        let base_mag = strength.clamp(0.0, MAX_BODY_SPEED * 0.5);
        let com = compute_weighted_com(&self.x, &self.inv_mass);
        let radial_com = vec3_sub(com, origin_world);
        let horiz = vec3_normalize([radial_com[0], 0.0, radial_com[2]]);
        let horiz_dir = if vec3_len_sq(horiz) > 1e-5 {
            horiz
        } else {
            [1.0, 0.0, 0.0]
        };
        let com_falloff = (1.0 - root_dist / max_radius).clamp(0.0, 1.0);
        let tumble_axis = vec3_cross(horiz_dir, [0.0, 1.0, 0.0]);
        let tumble_speed = (base_mag * com_falloff * 0.65).clamp(1.5, 9.0);
        let yaw_spin = jitter_signed(object_index, seed_tick, 0x62a1) * tumble_speed * 0.55;
        let roll_spin = jitter_signed(object_index, seed_tick, 0x73b2) * tumble_speed * 0.35;
        let blast_omega = [
            tumble_axis[0] * tumble_speed + horiz_dir[0] * roll_spin,
            yaw_spin,
            tumble_axis[2] * tumble_speed + horiz_dir[2] * roll_spin,
        ];

        for i in 0..self.x.len() {
            let pos = self.x[i];
            let delta = vec3_sub(pos, origin_world);
            let dist = vec3_len(delta);
            let falloff = (1.0 - dist / max_radius).clamp(0.0, 1.0);
            if falloff <= 0.0 {
                continue;
            }
            let dir = if dist > 1e-4 {
                let raw = vec3_scale(delta, 1.0 / dist);
                vec3_normalize([raw[0], raw[1].max(0.0), raw[2]])
            } else {
                [0.0, 1.0, 0.0]
            };
            let jitter = 1.0 + jitter_signed(object_index, seed_tick, i as u32) * 0.08;
            let mag = base_mag * falloff * jitter;
            let lift = 0.48 * mag;
            let rot_vel = vec3_cross(blast_omega, vec3_sub(pos, com));
            self.v[i] = clamp_velocity([
                self.v[i][0] + dir[0] * mag + rot_vel[0] * 0.5,
                self.v[i][1] + dir[1] * mag + lift + rot_vel[1] * 0.5,
                self.v[i][2] + dir[2] * mag + rot_vel[2] * 0.5,
            ]);
            self.omega[i] = clamp_body_omega(vec3_add(self.omega[i], blast_omega));
        }
        Some(woken_neighbors)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn advance(
        &mut self,
        rig: &RagdollRig,
        terrain: &dyn RagdollTerrainQuery,
        corpse_grid: &mut SleepingCorpseGrid,
        corpse_id: CorpseId,
        anim_target_bones_zup: Option<&[Mat4Cols]>,
        frame_dt: f32,
        config: &RagdollConfig,
    ) -> bool {
        if self.sleeping {
            return false;
        }
        let clamped_dt = if frame_dt.is_finite() {
            frame_dt.clamp(0.0, RAGDOLL_MAX_FRAME_DT)
        } else {
            0.0
        };
        self.accumulator += clamped_dt;
        while self.accumulator >= RAGDOLL_FIXED_DT && !self.sleeping {
            self.accumulator -= RAGDOLL_FIXED_DT;
            self.step_fixed(
                rig,
                terrain,
                corpse_grid,
                corpse_id,
                anim_target_bones_zup,
                config,
            );
        }
        !self.sleeping
    }

    pub fn step_fixed(
        &mut self,
        rig: &RagdollRig,
        terrain: &dyn RagdollTerrainQuery,
        corpse_grid: &mut SleepingCorpseGrid,
        corpse_id: CorpseId,
        anim_target_bones_zup: Option<&[Mat4Cols]>,
        config: &RagdollConfig,
    ) -> bool {
        if self.sleeping {
            return false;
        }
        let has_anim = self.prepare_anim_targets(rig, anim_target_bones_zup, config);
        self.x_frame_start.copy_from_slice(&self.x);
        self.q_frame_start.copy_from_slice(&self.q);
        let h = RAGDOLL_FIXED_DT / (SUBSTEPS as f32);
        for _ in 0..SUBSTEPS {
            self.substep_integrate(terrain, h, config);
            self.substep_solve_constraints(
                rig,
                terrain,
                corpse_grid,
                corpse_id,
                has_anim,
                h,
                config,
            );
            self.substep_update_velocities(rig, h, config);
            self.elapsed += h;
            self.active_time += h;
        }
        self.finish_fixed_step(rig, corpse_grid, corpse_id, config)
    }

    fn prepare_anim_targets(
        &mut self,
        rig: &RagdollRig,
        anim_target_bones_zup: Option<&[Mat4Cols]>,
        config: &RagdollConfig,
    ) -> bool {
        let Some(target_bones) = anim_target_bones_zup else {
            return false;
        };
        if self.elapsed >= config.active_blend_duration {
            return false;
        }
        let scale = self.model_transform.scale;
        self.anim_pos_scratch.resize(rig.bodies.len(), [0.0; 3]);
        self.anim_rot_scratch
            .resize(rig.bodies.len(), QUAT_IDENTITY);
        for (b_idx, b_def) in rig.bodies.iter().enumerate() {
            let (local_pos, local_rot) = if let Some(&m) = target_bones.get(b_def.bone_index) {
                bone_zup_to_yup(m, rig.part_scale)
            } else {
                (
                    rig.bind_pos_yup[b_def.bone_index],
                    rig.bind_rot_yup[b_def.bone_index],
                )
            };
            let bone_pos_w = self.model_transform.local_to_world_pos(local_pos);
            let bone_rot_w = self.model_transform.local_to_world_rot(local_rot);
            let q_body = quat_normalize(quat_mul(bone_rot_w, quat_conj(b_def.body_to_bone_rot)));
            let x_body = vec3_sub(
                bone_pos_w,
                quat_rotate_vec3(q_body, vec3_scale(b_def.body_to_bone_pos, scale)),
            );
            self.anim_pos_scratch[b_idx] = x_body;
            self.anim_rot_scratch[b_idx] = q_body;
        }
        true
    }

    fn substep_integrate(
        &mut self,
        terrain: &dyn RagdollTerrainQuery,
        h: f32,
        config: &RagdollConfig,
    ) {
        let air_damp = (-config.air_drag * h).exp();
        let ang_air_damp = (-config.angular_air_drag * h).exp();
        let water_damp = (-config.water_drag * h).exp();
        let ang_water_damp = (-config.water_drag * 1.4 * h).exp();
        self.splash_cooldown = (self.splash_cooldown - h).max(0.0);
        let init_pass = !self.submerged_initialized;
        self.submerged_initialized = true;
        let mut best_splash: Option<WaterEntryEvent> = None;

        self.active_contacts.clear();
        self.body_had_contact.fill(false);

        for i in 0..self.x.len() {
            self.x_prev[i] = self.x[i];
            self.q_prev[i] = self.q[i];
            let vy_before = self.v[i][1];
            self.v[i][1] -= config.gravity * h;
            let sample = terrain.sample(self.x[i][0], self.x[i][2]);
            let is_submerged = sample
                .water_y
                .is_some_and(|water_y| water_y > sample.ground_y && self.x[i][1] <= water_y);
            if let Some(water_y) = sample.water_y
                && is_submerged
            {
                if !init_pass && !self.body_submerged[i] && self.splash_cooldown <= 0.0 {
                    let down_speed = (-vy_before).max(-self.v[i][1]);
                    if down_speed >= WATER_SPLASH_MIN_SPEED
                        && best_splash.is_none_or(|b| down_speed > b.downward_speed)
                    {
                        best_splash = Some(WaterEntryEvent {
                            pos_world: [self.x[i][0], water_y, self.x[i][2]],
                            downward_speed: down_speed,
                        });
                    }
                }
                self.v[i][1] += config.water_buoyancy * h;
                self.v[i] = vec3_scale(self.v[i], water_damp);
                self.omega[i] = vec3_scale(self.omega[i], ang_water_damp);
            }
            self.body_submerged[i] = is_submerged;
            self.v[i] = clamp_velocity(vec3_scale(self.v[i], air_damp));
            self.omega[i] = clamp_body_omega(vec3_scale(self.omega[i], ang_air_damp));
            self.v_pre[i] = self.v[i];
            self.omega_pre[i] = self.omega[i];
            self.x[i] = vec3_add(self.x[i], vec3_scale(self.v[i], h));
            self.q[i] = integrate_quat(self.q[i], self.omega[i], h);
        }

        if let Some(ev) = best_splash {
            self.pending_water_entries.push(ev);
            self.splash_cooldown = RAGDOLL_SPLASH_COOLDOWN;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn substep_solve_constraints(
        &mut self,
        rig: &RagdollRig,
        terrain: &dyn RagdollTerrainQuery,
        corpse_grid: &SleepingCorpseGrid,
        corpse_id: CorpseId,
        has_anim: bool,
        h: f32,
        config: &RagdollConfig,
    ) {
        let inv_h2 = 1.0 / (h * h);
        let scale = self.model_transform.scale;
        let max_pile_height =
            (rig.approx_height * scale * config.max_pile_height_factor).clamp(2.0, 6.0);

        if has_anim && self.elapsed < config.active_blend_duration {
            let t = (1.0 - self.elapsed / config.active_blend_duration).clamp(0.0, 1.0);
            let s = t * t * self.active_scale;
            if s >= 1e-3 && config.active_blend_stiffness > 0.0 {
                let alpha_pos = (1.0 / (config.active_blend_stiffness * s)) * inv_h2;
                let alpha_rot = (1.0 / (config.active_blend_stiffness * 0.45 * s)) * inv_h2;
                for i in 0..self.x.len() {
                    let delta = vec3_sub(self.anim_pos_scratch[i], self.x[i]);
                    let d = vec3_len(delta);
                    if d > 1e-6 {
                        let dl = d / (self.inv_mass[i] + alpha_pos);
                        self.x[i] =
                            vec3_add(self.x[i], vec3_scale(delta, self.inv_mass[i] * dl / d));
                    }
                    let q_err = quat_mul(self.anim_rot_scratch[i], quat_conj(self.q[i]));
                    let (axis, angle) = quat_to_axis_angle(q_err);
                    if angle > 1e-5 {
                        let w_rot =
                            world_inv_inertia_quad(self.q[i], self.inv_inertia_local[i], axis);
                        if w_rot > 1e-8 {
                            let dl = angle / (w_rot + alpha_rot);
                            let dtheta = apply_world_inv_inertia(
                                self.q[i],
                                self.inv_inertia_local[i],
                                vec3_scale(axis, dl),
                            );
                            self.q[i] = apply_angular_delta(self.q[i], dtheta);
                        }
                    }
                }
            }
        }

        for joint in &rig.joints {
            self.solve_joint_positional(joint, scale);
            self.solve_joint_angular(joint);
            self.solve_joint_positional(joint, scale);
        }

        if !self.x.is_empty() {
            let dx = self.x[0][0] - self.anchor_xz[0];
            let dz = self.x[0][2] - self.anchor_xz[1];
            let d_xz = (dx * dx + dz * dz).sqrt();
            if d_xz > config.tether_free_radius {
                let err = d_xz - config.tether_free_radius;
                let alpha = config.tether_compliance * inv_h2;
                let dl = err / (self.inv_mass[0] + alpha);
                let corr = self.inv_mass[0] * dl / d_xz;
                self.x[0][0] -= corr * dx;
                self.x[0][2] -= corr * dz;

                let dx2 = self.x[0][0] - self.anchor_xz[0];
                let dz2 = self.x[0][2] - self.anchor_xz[1];
                let d2 = (dx2 * dx2 + dz2 * dz2).sqrt();
                if d2 > config.tether_max_radius {
                    let s = config.tether_max_radius / d2;
                    self.x[0][0] = self.anchor_xz[0] + dx2 * s;
                    self.x[0][2] = self.anchor_xz[1] + dz2 * s;
                }
            }
        }

        for i in 0..self.x.len() {
            let hl = self.half_length[i];
            let r_i = self.radius[i];
            let mut local_ys = [0.0f32; 3];
            let sample_count = if hl < 0.02 {
                local_ys[0] = 0.0;
                1
            } else if hl > 0.14 {
                local_ys[0] = -hl;
                local_ys[1] = hl;
                local_ys[2] = 0.0;
                3
            } else {
                local_ys[0] = -hl;
                local_ys[1] = hl;
                2
            };

            // Two mini-passes over capsule sample points prevent endpoint seesaw on flat surfaces.
            let mut corpse_lambda_acc = [0.0f32; 3];
            let mut terrain_lambda_acc = [0.0f32; 3];
            for pass in 0..2 {
                let relax = if pass == 0 && sample_count > 1 {
                    0.5
                } else {
                    1.0
                };
                for (si, &ly) in local_ys[..sample_count].iter().enumerate() {
                    let p_local = [0.0, ly, 0.0];
                    let mut p_world = vec3_add(self.x[i], quat_rotate_vec3(self.q[i], p_local));
                    let sample = terrain.sample(p_world[0], p_world[2]);
                    let ground_y = sample.ground_y;
                    let max_sphere_y = ground_y + max_pile_height;

                    // Resolve sleeping-corpse contacts before terrain so corpses cannot push bodies underground.
                    let mut best_corpse: Option<([f32; 3], f32)> = None;
                    corpse_grid.query_spheres(
                        p_world[0],
                        p_world[2],
                        r_i,
                        Some(corpse_id),
                        |sphere| {
                            if sphere.center[1] > max_sphere_y {
                                return;
                            }
                            let delta = vec3_sub(p_world, sphere.center);
                            let dist = vec3_len(delta);
                            let min_d = r_i + sphere.radius;
                            let pen = min_d - dist;
                            if pen > 0.0 && best_corpse.is_none_or(|(_, bp)| pen > bp) {
                                let raw_n = if dist > 1e-5 {
                                    vec3_scale(delta, 1.0 / dist)
                                } else {
                                    [0.0, 1.0, 0.0]
                                };
                                let n = vec3_normalize([raw_n[0], raw_n[1].max(0.25), raw_n[2]]);
                                best_corpse = Some((n, pen));
                            }
                        },
                    );

                    if let Some((n, pen)) = best_corpse {
                        let p_contact = vec3_sub(p_world, vec3_scale(n, r_i));
                        let r_c = vec3_sub(p_contact, self.x[i]);
                        let lambda_n = self.apply_single_body_positional(i, r_c, n, pen * relax);
                        corpse_lambda_acc[si] += lambda_n;
                        self.body_had_contact[i] = true;
                        self.body_contact_n[i] = n;
                        self.body_contact_mu[i] = config.corpse_friction;
                        if pass == 1 || sample_count == 1 {
                            self.active_contacts.push(BodyContact {
                                body_idx: i,
                                r_c,
                                normal: n,
                                lambda_n: corpse_lambda_acc[si],
                                mu: config.corpse_friction,
                                restitution: config.corpse_restitution,
                            });
                        }
                        p_world = vec3_add(self.x[i], quat_rotate_vec3(self.q[i], p_local));
                    }

                    let t_sample = terrain.sample(p_world[0], p_world[2]);
                    let t_ground_y = t_sample.ground_y;
                    let ground_n = sanitize_up_normal(t_sample.ground_normal);
                    let n_y = ground_n[1].max(0.35);
                    let pen_perp = r_i - (p_world[1] - t_ground_y) * n_y;
                    if pen_perp > 0.0 {
                        let p_contact = vec3_sub(p_world, vec3_scale(ground_n, r_i));
                        let r_c = vec3_sub(p_contact, self.x[i]);
                        let lambda_n =
                            self.apply_single_body_positional(i, r_c, ground_n, pen_perp * relax);
                        terrain_lambda_acc[si] += lambda_n;
                        self.body_had_contact[i] = true;
                        self.body_contact_n[i] = ground_n;
                        self.body_contact_mu[i] = config.terrain_friction;
                        if pass == 1 || sample_count == 1 {
                            self.active_contacts.push(BodyContact {
                                body_idx: i,
                                r_c,
                                normal: ground_n,
                                lambda_n: terrain_lambda_acc[si],
                                mu: config.terrain_friction,
                                restitution: config.terrain_restitution,
                            });
                        }
                        p_world = vec3_add(self.x[i], quat_rotate_vec3(self.q[i], p_local));
                    }

                    if pass == 1 || sample_count == 1 {
                        let min_floor_y = t_ground_y + r_i * 0.5;
                        if p_world[1] < min_floor_y {
                            let lift = min_floor_y - p_world[1];
                            self.x[i][1] += lift;
                            self.body_had_contact[i] = true;
                            self.body_contact_n[i] = ground_n;
                            self.body_contact_mu[i] = config.terrain_friction;
                        }
                    }
                }
                if sample_count == 1 {
                    break;
                }
            }
        }
    }

    fn apply_single_body_positional(
        &mut self,
        body_idx: usize,
        r_c: [f32; 3],
        normal: [f32; 3],
        penetration: f32,
    ) -> f32 {
        let r_cross_n = vec3_cross(r_c, normal);
        let w = self.inv_mass[body_idx]
            + world_inv_inertia_quad(
                self.q[body_idx],
                self.inv_inertia_local[body_idx],
                r_cross_n,
            );
        if w <= 1e-8 {
            return 0.0;
        }
        let lambda_n = penetration / w;
        let imp = vec3_scale(normal, lambda_n);
        self.x[body_idx] = vec3_add(self.x[body_idx], vec3_scale(imp, self.inv_mass[body_idx]));
        let dtheta = apply_world_inv_inertia(
            self.q[body_idx],
            self.inv_inertia_local[body_idx],
            vec3_cross(r_c, imp),
        );
        self.q[body_idx] = apply_angular_delta(self.q[body_idx], dtheta);
        lambda_n
    }

    fn solve_joint_positional(&mut self, joint: &JointDef, scale: f32) {
        let a = joint.parent;
        let b = joint.child;
        let r_a = quat_rotate_vec3(self.q[a], vec3_scale(joint.anchor_a_local, scale));
        let r_b = quat_rotate_vec3(self.q[b], vec3_scale(joint.anchor_b_local, scale));
        let p_a = vec3_add(self.x[a], r_a);
        let p_b = vec3_add(self.x[b], r_b);
        let delta = vec3_sub(p_b, p_a);
        let dist = vec3_len(delta);
        if dist < 1e-6 {
            return;
        }
        let n = vec3_scale(delta, 1.0 / dist);
        let ra_x_n = vec3_cross(r_a, n);
        let rb_x_n = vec3_cross(r_b, n);
        let w_a =
            self.inv_mass[a] + world_inv_inertia_quad(self.q[a], self.inv_inertia_local[a], ra_x_n);
        let w_b =
            self.inv_mass[b] + world_inv_inertia_quad(self.q[b], self.inv_inertia_local[b], rb_x_n);
        let w_sum = w_a + w_b;
        if w_sum <= 1e-8 {
            return;
        }
        let dl = dist / w_sum;
        let imp = vec3_scale(n, dl);

        self.x[a] = vec3_add(self.x[a], vec3_scale(imp, self.inv_mass[a]));
        let dtheta_a =
            apply_world_inv_inertia(self.q[a], self.inv_inertia_local[a], vec3_cross(r_a, imp));
        self.q[a] = apply_angular_delta(self.q[a], dtheta_a);

        self.x[b] = vec3_sub(self.x[b], vec3_scale(imp, self.inv_mass[b]));
        let dtheta_b =
            apply_world_inv_inertia(self.q[b], self.inv_inertia_local[b], vec3_cross(r_b, imp));
        self.q[b] = apply_angular_delta(self.q[b], vec3_scale(dtheta_b, -1.0));
    }

    fn apply_angular_correction(&mut self, a: usize, b: usize, axis_n: [f32; 3], angle: f32) {
        if angle <= 1e-6 {
            return;
        }
        let w_a = world_inv_inertia_quad(self.q[a], self.inv_inertia_local[a], axis_n);
        let w_b = world_inv_inertia_quad(self.q[b], self.inv_inertia_local[b], axis_n);
        let w_sum = w_a + w_b;
        if w_sum <= 1e-8 {
            return;
        }
        let dl = angle / w_sum;
        let imp = vec3_scale(axis_n, dl);
        let dtheta_a = apply_world_inv_inertia(self.q[a], self.inv_inertia_local[a], imp);
        let dtheta_b = apply_world_inv_inertia(self.q[b], self.inv_inertia_local[b], imp);
        self.q[a] = apply_angular_delta(self.q[a], dtheta_a);
        self.q[b] = apply_angular_delta(self.q[b], vec3_scale(dtheta_b, -1.0));
    }

    fn solve_joint_angular(&mut self, joint: &JointDef) {
        let a = joint.parent;
        let b = joint.child;
        match joint.kind {
            JointKind::Hinge {
                axis_a_local,
                axis_b_local,
                ref_a_local,
                ref_b_local,
                min_angle,
                max_angle,
            } => {
                let a_w = vec3_normalize(quat_rotate_vec3(self.q[a], axis_a_local));
                let b_w = vec3_normalize(quat_rotate_vec3(self.q[b], axis_b_local));
                let dot_ab = vec3_dot(a_w, b_w).clamp(-1.0, 1.0);
                let align_angle = dot_ab.acos();
                if align_angle > 1e-5 {
                    let cross = vec3_cross(a_w, b_w);
                    let n = if vec3_len_sq(cross) > 1e-8 {
                        vec3_normalize(cross)
                    } else {
                        any_orthogonal_unit(a_w)
                    };
                    self.apply_angular_correction(a, b, n, align_angle);
                }

                let a_w = vec3_normalize(quat_rotate_vec3(self.q[a], axis_a_local));
                let b_w = vec3_normalize(quat_rotate_vec3(self.q[b], axis_b_local));
                let shared_axis = {
                    let s = vec3_add(a_w, b_w);
                    if vec3_len_sq(s) > 1e-6 {
                        vec3_normalize(s)
                    } else {
                        a_w
                    }
                };
                let u_a = project_perp_unit(quat_rotate_vec3(self.q[a], ref_a_local), shared_axis);
                let u_b = project_perp_unit(quat_rotate_vec3(self.q[b], ref_b_local), shared_axis);
                let sin_phi = vec3_dot(vec3_cross(u_a, u_b), shared_axis);
                let cos_phi = vec3_dot(u_a, u_b);
                let phi = sin_phi.atan2(cos_phi);

                if phi < min_angle {
                    self.apply_angular_correction(
                        a,
                        b,
                        vec3_scale(shared_axis, -1.0),
                        min_angle - phi,
                    );
                } else if phi > max_angle {
                    self.apply_angular_correction(a, b, shared_axis, phi - max_angle);
                }
            }
            JointKind::SwingTwist {
                q_rest,
                max_swing,
                max_twist,
            } => {
                let rest_axis_in_a = quat_rotate_vec3(q_rest, [0.0, 1.0, 0.0]);
                let a_world = vec3_normalize(quat_rotate_vec3(self.q[a], rest_axis_in_a));
                let b_world = vec3_normalize(quat_rotate_vec3(self.q[b], [0.0, 1.0, 0.0]));
                let swing_angle = vec3_dot(a_world, b_world).clamp(-1.0, 1.0).acos();
                if swing_angle > max_swing {
                    let cross = vec3_cross(a_world, b_world);
                    let n = if vec3_len_sq(cross) > 1e-8 {
                        vec3_normalize(cross)
                    } else {
                        any_orthogonal_unit(a_world)
                    };
                    self.apply_angular_correction(a, b, n, swing_angle - max_swing);
                }

                let mut q_delta = quat_normalize(quat_mul(
                    quat_conj(q_rest),
                    quat_mul(quat_conj(self.q[a]), self.q[b]),
                ));
                if q_delta[3] < 0.0 {
                    q_delta = [-q_delta[0], -q_delta[1], -q_delta[2], -q_delta[3]];
                }
                let twist_norm_sq = q_delta[1] * q_delta[1] + q_delta[3] * q_delta[3];
                if twist_norm_sq > 1e-8 {
                    let inv_tn = 1.0 / twist_norm_sq.sqrt();
                    let ty = q_delta[1] * inv_tn;
                    let tw = q_delta[3] * inv_tn;
                    let twist_angle = 2.0 * ty.atan2(tw);
                    if twist_angle.abs() > max_twist {
                        let t_world = vec3_normalize(quat_rotate_vec3(self.q[b], [0.0, 1.0, 0.0]));
                        if twist_angle > max_twist {
                            self.apply_angular_correction(a, b, t_world, twist_angle - max_twist);
                        } else {
                            self.apply_angular_correction(
                                a,
                                b,
                                vec3_scale(t_world, -1.0),
                                -max_twist - twist_angle,
                            );
                        }
                    }
                }
            }
        }
    }

    fn substep_update_velocities(&mut self, rig: &RagdollRig, h: f32, config: &RagdollConfig) {
        let inv_h = 1.0 / h;
        for i in 0..self.x.len() {
            let v_raw = vec3_scale(vec3_sub(self.x[i], self.x_prev[i]), inv_h);
            let dq = quat_mul(self.q[i], quat_conj(self.q_prev[i]));
            let sign = if dq[3] < 0.0 {
                -2.0 * inv_h
            } else {
                2.0 * inv_h
            };
            let omega_raw = [dq[0] * sign, dq[1] * sign, dq[2] * sign];
            self.v[i] = clamp_velocity(v_raw);
            self.omega[i] = clamp_body_omega(omega_raw);
        }

        let lin_damp_frac = 1.0 - (-JOINT_LINEAR_DAMPING * h).exp();
        for joint in &rig.joints {
            let a = joint.parent;
            let b = joint.child;

            let omega_rel = vec3_sub(self.omega[b], self.omega[a]);
            let rel_speed = vec3_len(omega_rel);
            if rel_speed > 1e-6 {
                let u = vec3_scale(omega_rel, 1.0 / rel_speed);
                let w_a = world_inv_inertia_quad(self.q[a], self.inv_inertia_local[a], u);
                let w_b = world_inv_inertia_quad(self.q[b], self.inv_inertia_local[b], u);
                let w_sum = w_a + w_b;
                if w_sum > 1e-8 {
                    let ang_damp_frac = 1.0 - (-joint.angular_damping * h).exp();
                    let j_ang = (ang_damp_frac * rel_speed) / w_sum;
                    let imp = vec3_scale(u, j_ang);
                    self.omega[a] = vec3_add(
                        self.omega[a],
                        apply_world_inv_inertia(self.q[a], self.inv_inertia_local[a], imp),
                    );
                    self.omega[b] = vec3_sub(
                        self.omega[b],
                        apply_world_inv_inertia(self.q[b], self.inv_inertia_local[b], imp),
                    );
                }
            }

            let w_lin = self.inv_mass[a] + self.inv_mass[b];
            if w_lin > 1e-8 {
                let dv = vec3_scale(vec3_sub(self.v[b], self.v[a]), lin_damp_frac / w_lin);
                self.v[a] = vec3_add(self.v[a], vec3_scale(dv, self.inv_mass[a]));
                self.v[b] = vec3_sub(self.v[b], vec3_scale(dv, self.inv_mass[b]));
            }
        }

        let contacts_len = self.active_contacts.len();
        for ci in 0..contacts_len {
            let c = self.active_contacts[ci];
            let i = c.body_idx;
            let n = c.normal;
            let r_c = c.r_c;

            let v_c_pre = vec3_add(self.v_pre[i], vec3_cross(self.omega_pre[i], r_c));
            let v_n_pre = vec3_dot(v_c_pre, n);

            let v_c = vec3_add(self.v[i], vec3_cross(self.omega[i], r_c));
            let v_n = vec3_dot(v_c, n);
            // Use v_n_pre rather than post-projection v_n so depenetration never launches bodies upward,
            // and never inject upward impulse when the contact point was already separating (v_n_pre > 0).
            let dv_n = if v_n_pre < -config.restitution_velocity_threshold {
                (-c.restitution * v_n_pre) - v_n
            } else if v_n_pre <= 0.0 {
                -v_n
            } else {
                0.0
            };
            if dv_n.abs() > 1e-6 {
                let r_x_n = vec3_cross(r_c, n);
                let w_n = self.inv_mass[i]
                    + world_inv_inertia_quad(self.q[i], self.inv_inertia_local[i], r_x_n);
                if w_n > 1e-8 {
                    let j_n = dv_n / w_n;
                    let p_n = vec3_scale(n, j_n);
                    self.v[i] = vec3_add(self.v[i], vec3_scale(p_n, self.inv_mass[i]));
                    self.omega[i] = vec3_add(
                        self.omega[i],
                        apply_world_inv_inertia(
                            self.q[i],
                            self.inv_inertia_local[i],
                            vec3_cross(r_c, p_n),
                        ),
                    );
                }
            }

            let v_c = vec3_add(self.v[i], vec3_cross(self.omega[i], r_c));
            let v_t = vec3_sub(v_c, vec3_scale(n, vec3_dot(v_c, n)));
            let t_speed = vec3_len(v_t);
            if t_speed > 1e-6 {
                let t_dir = vec3_scale(v_t, 1.0 / t_speed);
                let r_x_t = vec3_cross(r_c, t_dir);
                let w_t = self.inv_mass[i]
                    + world_inv_inertia_quad(self.q[i], self.inv_inertia_local[i], r_x_t);
                if w_t > 1e-8 {
                    let mass_i = 1.0 / self.inv_mass[i].max(1e-6);
                    let f_n = (c.lambda_n * inv_h).max(mass_i * config.gravity * h);
                    let j_f_max = c.mu * f_n;
                    let j_stop = t_speed / w_t;
                    let j_f = j_stop.min(j_f_max);
                    let p_f = vec3_scale(t_dir, -j_f);
                    self.v[i] = vec3_add(self.v[i], vec3_scale(p_f, self.inv_mass[i]));
                    self.omega[i] = vec3_add(
                        self.omega[i],
                        apply_world_inv_inertia(
                            self.q[i],
                            self.inv_inertia_local[i],
                            vec3_cross(r_c, p_f),
                        ),
                    );
                }
            }
        }

        let spin_damp = (-CONTACT_SPIN_DAMPING * h).exp();
        let roll_lock = CONTACT_ROLL_FRICTION * config.gravity * h;
        for i in 0..self.x.len() {
            if self.body_had_contact[i] {
                let n = self.body_contact_n[i];
                let v_t = vec3_sub(self.v[i], vec3_scale(n, vec3_dot(self.v[i], n)));
                let t_speed = vec3_len(v_t);
                if t_speed > 1e-6 {
                    let dv_static = self.body_contact_mu[i] * config.gravity * h;
                    if t_speed <= dv_static {
                        self.v[i] = vec3_sub(self.v[i], v_t);
                    } else {
                        self.v[i] = vec3_sub(self.v[i], vec3_scale(v_t, dv_static / t_speed));
                    }
                }
                let w = vec3_scale(self.omega[i], spin_damp);
                let w_len = vec3_len(w);
                self.omega[i] = if w_len <= roll_lock {
                    [0.0; 3]
                } else {
                    vec3_scale(w, 1.0 - roll_lock / w_len)
                };
            }
        }

        let any_contact = self.body_had_contact.iter().any(|&c| c);
        if any_contact {
            let low_lin_damp = (-10.0 * h).exp();
            let low_lin_lock = 2.5 * h;
            let low_ang_damp = (-26.0 * h).exp();
            let low_ang_lock = 70.0 * h;
            for i in 0..self.x.len() {
                let lin_sq = vec3_len_sq(self.v[i]);
                let ang_sq = vec3_len_sq(self.omega[i]);
                if lin_sq < 0.16 * 0.16 && ang_sq < 2.4 * 2.4 {
                    let v = vec3_scale(self.v[i], low_lin_damp);
                    let v_len = vec3_len(v);
                    self.v[i] = if v_len <= low_lin_lock {
                        [0.0; 3]
                    } else {
                        vec3_scale(v, 1.0 - low_lin_lock / v_len)
                    };
                    let w = vec3_scale(self.omega[i], low_ang_damp);
                    let w_len = vec3_len(w);
                    self.omega[i] = if w_len <= low_ang_lock {
                        [0.0; 3]
                    } else {
                        vec3_scale(w, 1.0 - low_ang_lock / w_len)
                    };
                }
            }
        }

        for i in 0..self.x.len() {
            self.v[i] = clamp_velocity(self.v[i]);
            self.omega[i] = clamp_body_omega(self.omega[i]);
            if !self.q[i].iter().all(|c| c.is_finite()) {
                self.q[i] = QUAT_IDENTITY;
            }
        }
    }

    fn finish_fixed_step(
        &mut self,
        rig: &RagdollRig,
        corpse_grid: &mut SleepingCorpseGrid,
        corpse_id: CorpseId,
        config: &RagdollConfig,
    ) -> bool {
        let inv_dt = 1.0 / RAGDOLL_FIXED_DT;
        let mut max_lin = 0.0f32;
        let mut max_ang = 0.0f32;
        for i in 0..self.x.len() {
            let lin = vec3_len(vec3_sub(self.x[i], self.x_frame_start[i])) * inv_dt;
            let dq = quat_mul(self.q[i], quat_conj(self.q_frame_start[i]));
            let (_, ang_delta) = quat_to_axis_angle(dq);
            let ang = ang_delta * inv_dt;
            max_lin = max_lin.max(lin);
            max_ang = max_ang.max(ang);
        }
        if max_lin < config.sleep_speed_threshold && max_ang < config.sleep_ang_speed_threshold {
            self.quiet_time += RAGDOLL_FIXED_DT;
        } else {
            self.quiet_time = 0.0;
        }
        if self.quiet_time + 1e-4 >= config.sleep_quiet_duration
            || self.active_time + 1e-4 >= config.sleep_hard_cap
        {
            self.sleeping = true;
            self.v.fill([0.0; 3]);
            self.omega.fill([0.0; 3]);
            self.bake_bones_zup(rig);
            let aabb = self.aabb_2d();
            let spheres = self.core_spheres(rig);
            corpse_grid.insert(corpse_id, aabb, spheres);
            return false;
        }
        self.bake_bones_zup(rig);
        true
    }

    pub fn bake_bones_zup(&mut self, rig: &RagdollRig) {
        let scale = self.model_transform.scale;
        self.world_bone_pos_scratch.resize(rig.bone_count, [0.0; 3]);
        self.world_bone_rot_scratch
            .resize(rig.bone_count, QUAT_IDENTITY);
        self.cached_bones_zup.resize(rig.bone_count, MAT4_IDENTITY);

        for (b, &role) in rig.bone_roles.iter().enumerate() {
            match role {
                BoneRole::Body(b_idx) => {
                    let b_def = &rig.bodies[b_idx];
                    let q_body = self.q[b_idx];
                    self.world_bone_pos_scratch[b] = vec3_add(
                        self.x[b_idx],
                        quat_rotate_vec3(q_body, vec3_scale(b_def.body_to_bone_pos, scale)),
                    );
                    self.world_bone_rot_scratch[b] =
                        quat_normalize(quat_mul(q_body, b_def.body_to_bone_rot));
                }
                BoneRole::RigidChild(rc_idx) => {
                    let rc = rig.rigid_children[rc_idx];
                    let p_pos = self.world_bone_pos_scratch[rc.parent_bone];
                    let p_rot = self.world_bone_rot_scratch[rc.parent_bone];
                    self.world_bone_pos_scratch[b] = vec3_add(
                        p_pos,
                        quat_rotate_vec3(p_rot, vec3_scale(rc.local_offset_yup, scale)),
                    );
                    self.world_bone_rot_scratch[b] =
                        quat_normalize(quat_mul(p_rot, rc.local_rot_yup));
                }
                BoneRole::Attachment(att_idx) => {
                    let att = &rig.attachments[att_idx];
                    if let Some(pb) = att.parent_bone {
                        let p_pos = self.world_bone_pos_scratch[pb];
                        let p_rot = self.world_bone_rot_scratch[pb];
                        self.world_bone_pos_scratch[b] = vec3_add(
                            p_pos,
                            quat_rotate_vec3(p_rot, vec3_scale(att.local_offset_yup, scale)),
                        );
                        self.world_bone_rot_scratch[b] =
                            quat_normalize(quat_mul(p_rot, att.local_rot_yup));
                    }
                }
            }
            let local_pos = self
                .model_transform
                .world_to_local_pos(self.world_bone_pos_scratch[b]);
            let local_rot = self
                .model_transform
                .world_to_local_rot(self.world_bone_rot_scratch[b]);
            self.cached_bones_zup[b] = bone_yup_to_zup(local_pos, local_rot, rig.part_scale);
        }
    }
}

#[derive(Clone, Debug)]
pub struct DetachedProp {
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub rot: [f32; 4],
    pub ang_vel: [f32; 3],
    pub radius: f32,
    pub scale: f32,
    pub friction: f32,
    pub restitution: f32,
    elapsed: f32,
    active_time: f32,
    quiet_time: f32,
    sleeping: bool,
    submerged: bool,
    submerged_initialized: bool,
    touched_ground: bool,
}

impl DetachedProp {
    pub fn spawn(
        pos: [f32; 3],
        vel: [f32; 3],
        rot: [f32; 4],
        ang_vel: [f32; 3],
        radius: f32,
        scale: f32,
    ) -> Self {
        Self {
            pos,
            vel: clamp_velocity(vel),
            rot: quat_normalize(rot),
            ang_vel: clamp_ang_velocity(ang_vel),
            radius: radius.clamp(0.04, 0.35),
            scale: if scale.is_finite() && scale > 1e-4 {
                scale
            } else {
                1.0
            },
            friction: DETACHED_PROP_FRICTION,
            restitution: DETACHED_PROP_RESTITUTION,
            elapsed: 0.0,
            active_time: 0.0,
            quiet_time: 0.0,
            sleeping: false,
            submerged: false,
            submerged_initialized: false,
            touched_ground: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_from_attachment(
        pos: [f32; 3],
        parent_vel: [f32; 3],
        rot: [f32; 4],
        scale: f32,
        object_index: u32,
        death_tick: u32,
        attachment_index: u32,
    ) -> Self {
        let angle = ragdoll_visual_unit_f32(
            u64::from(object_index),
            u64::from(death_tick),
            u64::from(attachment_index) ^ 0x1111_2222,
        ) * std::f32::consts::TAU;
        let horiz = 0.9
            + ragdoll_visual_unit_f32(
                u64::from(object_index),
                u64::from(death_tick),
                u64::from(attachment_index) ^ 0x3333_4444,
            ) * 1.1;
        let lift = 1.2
            + ragdoll_visual_unit_f32(
                u64::from(object_index),
                u64::from(death_tick),
                u64::from(attachment_index) ^ 0x5555_6666,
            ) * 1.3;
        let vel = [
            parent_vel[0] + angle.cos() * horiz,
            parent_vel[1].max(0.0) + lift,
            parent_vel[2] + angle.sin() * horiz,
        ];
        let spin =
            |salt: u32| jitter_signed(object_index, death_tick, attachment_index ^ salt) * 7.5;
        let ang_vel = [spin(0x7777_1111), spin(0x8888_2222), spin(0x9999_3333)];
        Self::spawn(pos, vel, rot, ang_vel, 0.10, scale)
    }

    pub fn is_sleeping(&self) -> bool {
        self.sleeping
    }

    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    pub fn touched_ground(&self) -> bool {
        self.touched_ground
    }

    pub fn wake(&mut self) {
        self.sleeping = false;
        self.quiet_time = 0.0;
        self.active_time = 0.0;
    }

    pub fn apply_blast_impulse(
        &mut self,
        origin_world: [f32; 3],
        max_radius: f32,
        strength: f32,
        seed_tick: u32,
        seed_id: u32,
    ) -> bool {
        if max_radius <= 1e-4 || strength <= 0.0 || !max_radius.is_finite() || !strength.is_finite()
        {
            return false;
        }
        let delta = vec3_sub(self.pos, origin_world);
        let dist = vec3_len(delta);
        if dist >= max_radius {
            return false;
        }
        self.wake();
        let falloff = (1.0 - dist / max_radius).clamp(0.0, 1.0);
        let dir = if dist > 1e-4 {
            let raw = vec3_scale(delta, 1.0 / dist);
            vec3_normalize([raw[0], raw[1].max(0.0), raw[2]])
        } else {
            [0.0, 1.0, 0.0]
        };
        let jitter = 1.0 + jitter_signed(seed_id, seed_tick, 0x4123) * 0.12;
        let mag = strength.clamp(0.0, MAX_BODY_SPEED * 0.6) * falloff * jitter;
        self.vel = clamp_velocity([
            self.vel[0] + dir[0] * mag,
            self.vel[1] + dir[1] * mag + 0.48 * mag,
            self.vel[2] + dir[2] * mag,
        ]);
        let spin_scale = (mag * 1.4).clamp(2.0, 16.0);
        self.ang_vel = clamp_ang_velocity([
            self.ang_vel[0] + jitter_signed(seed_id, seed_tick, 0x5101) * spin_scale,
            self.ang_vel[1] + jitter_signed(seed_id, seed_tick, 0x5102) * spin_scale,
            self.ang_vel[2] + jitter_signed(seed_id, seed_tick, 0x5103) * spin_scale,
        ]);
        true
    }

    pub fn step_fixed(
        &mut self,
        terrain: &dyn RagdollTerrainQuery,
        config: &RagdollConfig,
    ) -> Option<WaterEntryEvent> {
        if self.sleeping {
            return None;
        }
        let h = RAGDOLL_FIXED_DT / (PROP_SUBSTEPS as f32);
        let air_damp = (-config.air_drag * h).exp();
        let ang_air_damp = (-0.8 * h).exp();
        let water_damp = (-config.water_drag * h).exp();
        let ang_water_damp = (-config.water_drag * 1.4 * h).exp();
        let contact_ang_damp = (-10.0 * h).exp();
        let mut splash = None;

        for _ in 0..PROP_SUBSTEPS {
            let vy_before = self.vel[1];
            self.vel[1] -= config.gravity * h;
            let sample = terrain.sample(self.pos[0], self.pos[2]);
            let is_submerged = sample
                .water_y
                .is_some_and(|water_y| water_y > sample.ground_y && self.pos[1] <= water_y);
            let init_pass = !self.submerged_initialized;
            self.submerged_initialized = true;
            if let Some(water_y) = sample.water_y
                && is_submerged
            {
                if !init_pass && !self.submerged {
                    let down_speed = (-vy_before).max(-self.vel[1]);
                    if down_speed >= WATER_SPLASH_MIN_SPEED && splash.is_none() {
                        splash = Some(WaterEntryEvent {
                            pos_world: [self.pos[0], water_y, self.pos[2]],
                            downward_speed: down_speed,
                        });
                    }
                }
                self.vel[1] += config.water_buoyancy * 0.65 * h;
                self.vel = vec3_scale(self.vel, water_damp);
                self.ang_vel = vec3_scale(self.ang_vel, ang_water_damp);
            }
            self.submerged = is_submerged;
            self.vel = clamp_velocity(vec3_scale(self.vel, air_damp));
            self.ang_vel = clamp_ang_velocity(vec3_scale(self.ang_vel, ang_air_damp));

            self.pos = vec3_add(self.pos, vec3_scale(self.vel, h));
            self.rot = integrate_quat(self.rot, self.ang_vel, h);

            let post_sample = terrain.sample(self.pos[0], self.pos[2]);
            let ground_n = sanitize_up_normal(post_sample.ground_normal);
            let n_y = ground_n[1].max(0.35);
            let pen_perp = self.radius - (self.pos[1] - post_sample.ground_y) * n_y;
            let min_floor_y = post_sample.ground_y + self.radius * 0.5;
            if pen_perp > 0.0 || self.pos[1] < min_floor_y {
                self.touched_ground = true;
                if pen_perp > 0.0 {
                    self.pos = vec3_add(self.pos, vec3_scale(ground_n, pen_perp));
                }
                if self.pos[1] < min_floor_y {
                    self.pos[1] = min_floor_y;
                }
                let v_n = vec3_dot(self.vel, ground_n);
                let v_t = vec3_sub(self.vel, vec3_scale(ground_n, v_n));
                let v_n_new = if v_n < -config.restitution_velocity_threshold {
                    -self.restitution * v_n
                } else {
                    v_n.max(0.0)
                };
                let t_speed = vec3_len(v_t);
                let dv_fric = self.friction * (-v_n).max(config.gravity * h);
                let v_t_new = if t_speed <= dv_fric {
                    [0.0; 3]
                } else {
                    vec3_scale(v_t, 1.0 - dv_fric / t_speed)
                };
                self.vel = clamp_velocity(vec3_add(vec3_scale(ground_n, v_n_new), v_t_new));
                self.ang_vel = vec3_scale(self.ang_vel, contact_ang_damp);
                if t_speed > 0.08 {
                    let roll_axis = vec3_cross(ground_n, v_t_new);
                    let roll_w = vec3_scale(roll_axis, 0.25 / self.radius.max(0.06));
                    self.ang_vel = clamp_ang_velocity(vec3_lerp(self.ang_vel, roll_w, 0.15));
                } else if vec3_len(self.ang_vel) < PROP_SLEEP_ANG_SPEED {
                    self.ang_vel = [0.0; 3];
                }
            }
            self.elapsed += h;
            self.active_time += h;
        }

        let lin_speed = vec3_len(self.vel);
        let ang_speed = vec3_len(self.ang_vel);
        if lin_speed < config.sleep_speed_threshold && ang_speed < PROP_SLEEP_ANG_SPEED {
            self.quiet_time += RAGDOLL_FIXED_DT;
        } else {
            self.quiet_time = 0.0;
        }
        if self.quiet_time + 1e-4 >= config.sleep_quiet_duration
            || self.active_time + 1e-4 >= config.sleep_hard_cap
        {
            self.sleeping = true;
            self.vel = [0.0; 3];
            self.ang_vel = [0.0; 3];
        }
        splash
    }

    pub fn world_matrix(&self) -> Mat4Cols {
        let mut m = mat4_from_unit_quat_translation(quat_normalize(self.rot), self.pos);
        for col in m.iter_mut().take(3) {
            for entry in col.iter_mut().take(3) {
                *entry *= self.scale;
            }
        }
        m
    }
}

pub struct ActiveRagdollItem<'a> {
    pub corpse_id: CorpseId,
    pub rig: &'a RagdollRig,
    pub instance: &'a mut RagdollInstance,
    pub anim_target_bones_zup: Option<&'a [Mat4Cols]>,
}

pub fn step_active_ragdolls_fixed(
    items: &mut [ActiveRagdollItem<'_>],
    terrain: &dyn RagdollTerrainQuery,
    corpse_grid: &mut SleepingCorpseGrid,
    config: &RagdollConfig,
) {
    let mut has_anim = Vec::with_capacity(items.len());
    for item in items.iter_mut() {
        let active = !item.instance.sleeping
            && item
                .instance
                .prepare_anim_targets(item.rig, item.anim_target_bones_zup, config);
        if !item.instance.sleeping {
            item.instance
                .x_frame_start
                .copy_from_slice(&item.instance.x);
            item.instance
                .q_frame_start
                .copy_from_slice(&item.instance.q);
        }
        has_anim.push(active);
    }

    let h = RAGDOLL_FIXED_DT / (SUBSTEPS as f32);
    for _ in 0..SUBSTEPS {
        for item in items.iter_mut() {
            if !item.instance.sleeping {
                item.instance.substep_integrate(terrain, h, config);
            }
        }
        separate_active_ragdoll_pelvises(items, h, config.pelvis_separation_compliance);
        for (idx, item) in items.iter_mut().enumerate() {
            if !item.instance.sleeping {
                item.instance.substep_solve_constraints(
                    item.rig,
                    terrain,
                    corpse_grid,
                    item.corpse_id,
                    has_anim[idx],
                    h,
                    config,
                );
                item.instance.substep_update_velocities(item.rig, h, config);
                item.instance.elapsed += h;
                item.instance.active_time += h;
            }
        }
    }

    for item in items.iter_mut() {
        if !item.instance.sleeping {
            item.instance
                .finish_fixed_step(item.rig, corpse_grid, item.corpse_id, config);
        }
    }
}

fn separate_active_ragdoll_pelvises(items: &mut [ActiveRagdollItem<'_>], h: f32, compliance: f32) {
    let count = items.len();
    if count < 2 {
        return;
    }
    let aabbs: Vec<Option<Aabb2d>> = items
        .iter()
        .map(|it| {
            if it.instance.sleeping || it.instance.x.is_empty() {
                None
            } else {
                Some(it.instance.aabb_2d())
            }
        })
        .collect();
    let alpha = compliance / (h * h);

    for i in 0..count {
        let Some(aabb_a) = aabbs[i] else {
            continue;
        };
        let (left, right) = items.split_at_mut(i + 1);
        let a = &mut left[i].instance;
        for (offset, item_b) in right.iter_mut().enumerate() {
            let j = i + 1 + offset;
            let Some(aabb_b) = aabbs[j] else {
                continue;
            };
            if !aabb_a.overlaps(&aabb_b) {
                continue;
            }
            let b = &mut item_b.instance;
            let delta = vec3_sub(b.x[0], a.x[0]);
            let dist = vec3_len(delta);
            let min_d = a.radius[0] + b.radius[0];
            if dist >= min_d {
                continue;
            }
            let w_sum = a.inv_mass[0] + b.inv_mass[0];
            if w_sum <= 0.0 {
                continue;
            }
            let dir = if dist > 1e-5 {
                vec3_scale(delta, 1.0 / dist)
            } else {
                let angle =
                    ((i as f32) * 1.618 + (j as f32) * 2.399).rem_euclid(std::f32::consts::TAU);
                [angle.cos(), 0.0, angle.sin()]
            };
            let dl = (min_d - dist) / (w_sum + alpha);
            let corr = vec3_scale(dir, dl);
            a.x[0] = vec3_sub(a.x[0], vec3_scale(corr, a.inv_mass[0]));
            b.x[0] = vec3_add(b.x[0], vec3_scale(corr, b.inv_mass[0]));
        }
    }
}

pub fn build_ragdoll_bone_remap(
    primary_bone_names: &[String],
    secondary_part: &PreparedSkmdPart,
) -> Vec<Option<usize>> {
    let secondary_names = secondary_part.bone_names();
    let mut map = Vec::with_capacity(secondary_names.len());
    let mut any_match = false;
    for name in secondary_names {
        let found = primary_bone_names.iter().position(|n| n == name);
        if found.is_some() {
            any_match = true;
        }
        map.push(found);
    }
    if !any_match && secondary_names.len() == primary_bone_names.len() {
        for (i, slot) in map.iter_mut().enumerate() {
            *slot = Some(i);
        }
    }
    map
}

pub fn remap_bones_zup_into(
    primary_bones_zup: &[Mat4Cols],
    secondary_part: &PreparedSkmdPart,
    remap: &[Option<usize>],
    out_bones: &mut Vec<Mat4Cols>,
) {
    let bone_count = secondary_part.bone_names().len();
    out_bones.clear();
    out_bones.resize(bone_count, MAT4_IDENTITY);
    let parents = secondary_part.bone_parents();
    let bind_local = secondary_part.bind_local();
    let bind_world = secondary_part.bind_world();

    for i in 0..bone_count {
        if let Some(pi) = remap.get(i).copied().flatten()
            && let Some(&m) = primary_bones_zup.get(pi)
        {
            out_bones[i] = m;
        } else {
            let parent = parents[i];
            out_bones[i] = if parent >= 0 && (parent as usize) < i {
                mat4_mul(out_bones[parent as usize], bind_local[i])
            } else {
                bind_world[i]
            };
        }
    }
}

pub fn blend_bones_zup_into(
    from_bones_zup: &[Mat4Cols],
    to_bones_zup: &[Mat4Cols],
    t: f32,
    out_bones: &mut Vec<Mat4Cols>,
) {
    let count = from_bones_zup.len().min(to_bones_zup.len());
    let alpha = t.clamp(0.0, 1.0);
    out_bones.clear();
    out_bones.reserve(count);
    for i in 0..count {
        let (p0, q0) = bone_zup_decompose(from_bones_zup[i]);
        let (p1, q1) = bone_zup_decompose(to_bones_zup[i]);
        let p = vec3_lerp(p0, p1, alpha);
        let q = quat_slerp(q0, q1, alpha);
        out_bones.push(mat4_from_unit_quat_translation(q, p));
    }
}

pub fn bone_zup_to_yup(bone_zup: Mat4Cols, part_scale: f32) -> ([f32; 3], [f32; 4]) {
    let s = if part_scale.is_finite() && part_scale > 0.0 {
        part_scale
    } else {
        1.0
    };
    let pos_yup = [bone_zup[3][0] * s, bone_zup[3][2] * s, -bone_zup[3][1] * s];
    let c0 = [bone_zup[0][0], bone_zup[0][2], -bone_zup[0][1]];
    let c1 = [bone_zup[2][0], bone_zup[2][2], -bone_zup[2][1]];
    let c2 = [-bone_zup[1][0], -bone_zup[1][2], bone_zup[1][1]];
    let (u0, u1, u2) = orthonormalize_basis(c0, c1, c2);
    (pos_yup, quat_from_mat3(u0, u1, u2))
}

pub fn bone_yup_to_zup(pos_yup: [f32; 3], rot_yup: [f32; 4], part_scale: f32) -> Mat4Cols {
    let inv_s = if part_scale.is_finite() && part_scale > 1e-6 {
        1.0 / part_scale
    } else {
        1.0
    };
    let t_zup = [pos_yup[0] * inv_s, -pos_yup[2] * inv_s, pos_yup[1] * inv_s];
    let m = mat4_from_unit_quat_translation(quat_normalize(rot_yup), [0.0; 3]);
    let y0 = [m[0][0], m[0][1], m[0][2]];
    let y1 = [m[1][0], m[1][1], m[1][2]];
    let y2 = [m[2][0], m[2][1], m[2][2]];
    [
        [y0[0], -y0[2], y0[1], 0.0],
        [-y2[0], y2[2], -y2[1], 0.0],
        [y1[0], -y1[2], y1[1], 0.0],
        [t_zup[0], t_zup[1], t_zup[2], 1.0],
    ]
}

fn bone_zup_decompose(m: Mat4Cols) -> ([f32; 3], [f32; 4]) {
    let pos = [m[3][0], m[3][1], m[3][2]];
    let (c0, c1, c2) = orthonormalize_basis(
        [m[0][0], m[0][1], m[0][2]],
        [m[1][0], m[1][1], m[1][2]],
        [m[2][0], m[2][1], m[2][2]],
    );
    (pos, quat_from_mat3(c0, c1, c2))
}

fn compute_weighted_com(x: &[[f32; 3]], inv_mass: &[f32]) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    let mut total_m = 0.0f32;
    for (&pos, &w) in x.iter().zip(inv_mass) {
        let m = 1.0 / w.max(1e-6);
        sum[0] += pos[0] * m;
        sum[1] += pos[1] * m;
        sum[2] += pos[2] * m;
        total_m += m;
    }
    if total_m > 1e-6 {
        vec3_scale(sum, 1.0 / total_m)
    } else {
        x.first().copied().unwrap_or([0.0; 3])
    }
}

fn apply_death_impulse(
    v: &mut [[f32; 3]],
    omega: &mut [[f32; 3]],
    x: &[[f32; 3]],
    rig: &RagdollRig,
    params: &DeathImpulseParams,
) {
    if v.is_empty() {
        return;
    }
    let dir_from_origin = params.impact_origin_world.and_then(|origin| {
        let d = vec3_sub(params.unit_pos_world, origin);
        if vec3_len_sq(d) > 1e-6 {
            Some(vec3_normalize(d))
        } else {
            None
        }
    });
    let base_dir = dir_from_origin.unwrap_or_else(|| {
        let f = vec3_normalize(params.unit_facing_dir_world);
        if vec3_len_sq(f) < 1e-6 {
            [1.0, 0.0, 0.0]
        } else if params.from_behind {
            f
        } else {
            [-f[0], -f[1], -f[2]]
        }
    });

    let speed_clamped = if params.impact_speed.is_finite() {
        params.impact_speed.clamp(0.0, MAX_IMPACT_SPEED)
    } else {
        0.0
    };
    let mag = speed_clamped * IMPACT_SPEED_TO_WORLD;

    let (min_y, max_y) = x
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[1]), hi.max(p[1]))
        });
    let body_h = (max_y - min_y).max(0.3);

    let mut com = [0.0f32; 3];
    let mut total_m = 0.0f32;
    for (b_idx, &pos) in x.iter().enumerate() {
        let m = rig.bodies[b_idx].mass;
        com[0] += pos[0] * m;
        com[1] += pos[1] * m;
        com[2] += pos[2] * m;
        total_m += m;
    }
    if total_m > 1e-6 {
        com = vec3_scale(com, 1.0 / total_m);
    }

    let raw_horiz = [base_dir[0], 0.0, base_dir[2]];
    let horiz_base = if vec3_len_sq(raw_horiz) > 1e-5 {
        vec3_normalize(raw_horiz)
    } else {
        let f = vec3_normalize([
            params.unit_facing_dir_world[0],
            0.0,
            params.unit_facing_dir_world[2],
        ]);
        if vec3_len_sq(f) < 1e-5 {
            [1.0, 0.0, 0.0]
        } else if params.from_behind {
            f
        } else {
            [-f[0], 0.0, -f[2]]
        }
    };
    let topple_yaw = jitter_signed(params.object_index, params.death_tick, 0x517c_c1b7) * 0.30;
    let (ty_s, ty_c) = topple_yaw.sin_cos();
    let fall_dir = [
        horiz_base[0] * ty_c - horiz_base[2] * ty_s,
        0.0,
        horiz_base[0] * ty_s + horiz_base[2] * ty_c,
    ];
    let topple_axis = vec3_cross(fall_dir, [0.0, 1.0, 0.0]);
    let side_bias = jitter_signed(params.object_index, params.death_tick, 0x2c92_77b5) * 0.25;

    if params.is_explode {
        let launch_speed = (mag * 1.15).clamp(4.0, 14.5);
        let lift = (0.46 * launch_speed).max(3.2);
        let tumble_rate = (launch_speed * 0.65).clamp(3.2, 8.5);
        let yaw_spin =
            jitter_signed(params.object_index, params.death_tick, 0x3b4d_91a5) * tumble_rate * 0.55;
        let roll_spin =
            jitter_signed(params.object_index, params.death_tick, 0x71e2_4419) * tumble_rate * 0.35;
        let base_omega = [
            topple_axis[0] * tumble_rate + fall_dir[0] * roll_spin,
            yaw_spin,
            topple_axis[2] * tumble_rate + fall_dir[2] * roll_spin,
        ];

        for b_idx in 0..x.len() {
            let pos = x[b_idx];
            let bone_idx = rig.bodies[b_idx].bone_index as u32;
            let j_mag =
                1.0 + jitter_signed(params.object_index, params.death_tick, bone_idx) * 0.08;
            let rot_vel = vec3_cross(base_omega, vec3_sub(pos, com));
            v[b_idx] = clamp_velocity([
                fall_dir[0] * launch_speed * j_mag + rot_vel[0],
                (base_dir[1].max(0.0) * launch_speed * 0.45 + lift) * j_mag + rot_vel[1],
                fall_dir[2] * launch_speed * j_mag + rot_vel[2],
            ]);
            omega[b_idx] = clamp_body_omega(vec3_scale(base_omega, j_mag));
        }
        return;
    }

    // Apply a coherent COM-relative toppling velocity field so standing bodies fall stiffly without joint snapping.
    let trans_speed = (mag * 0.65).min(7.5);
    let topple_rate = (2.15 + (mag * 0.60).min(3.5)) / body_h.clamp(0.7, 1.8);
    let yaw_spin = side_bias * 1.8;
    let base_omega = [
        topple_axis[0] * topple_rate + fall_dir[0] * side_bias * 1.2,
        yaw_spin,
        topple_axis[2] * topple_rate + fall_dir[2] * side_bias * 1.2,
    ];
    let base_v = vec3_scale(fall_dir, trans_speed);

    for b_idx in 0..x.len() {
        let pos = x[b_idx];
        let bone_idx = rig.bodies[b_idx].bone_index as u32;
        let j_mag = 1.0 + jitter_signed(params.object_index, params.death_tick, bone_idx) * 0.06;
        let rot_vel = vec3_cross(base_omega, vec3_sub(pos, com));
        v[b_idx] = clamp_velocity(vec3_scale(vec3_add(base_v, rot_vel), j_mag));
        omega[b_idx] = clamp_body_omega(vec3_scale(base_omega, j_mag));
    }
}

pub fn ragdoll_visual_hash(a: u64, b: u64, c: u64) -> u64 {
    let mixed = splitmix64(a.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ b);
    splitmix64(mixed ^ c.wrapping_mul(0xbf58_476d_1ce4_e5b9))
}

pub fn ragdoll_visual_unit_f32(a: u64, b: u64, c: u64) -> f32 {
    let h = ragdoll_visual_hash(a, b, c);
    ((h >> 40) as f32) / ((1u32 << 24) as f32)
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn jitter_signed(object_index: u32, tick: u32, salt: u32) -> f32 {
    let seed = (u64::from(object_index) << 32) ^ u64::from(tick) ^ (u64::from(salt) << 16);
    let h = splitmix64(seed);
    let unit = ((h >> 40) as f32) / ((1u32 << 24) as f32);
    unit * 2.0 - 1.0
}

fn is_trunk_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("spine")
        || lower.contains("chest")
        || lower.contains("neck")
        || lower.contains("head")
        || lower.contains("torso")
        || lower.contains("pelvis")
}

fn is_spine_segment_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("spine")
        || lower.contains("chest")
        || lower.contains("torso")
        || lower.contains("pelvis")
        || lower.contains("waist")
}

fn is_neck_bone_name(name: &str) -> bool {
    name.to_ascii_lowercase().contains("neck")
}

fn is_head_bone_name(name: &str) -> bool {
    name.to_ascii_lowercase().contains("head")
}

fn is_clavicle_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("clavicle") || lower.contains("collar")
}

fn is_hip_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("thigh") || lower.contains("hip")
}

fn is_shoulder_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.contains("upperarm") || lower.contains("shoulder") || lower.contains("arm"))
        && !lower.contains("forearm")
}

fn is_knee_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("calf") || lower.contains("knee") || lower.contains("shin")
}

fn is_elbow_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("forearm") || lower.contains("elbow")
}

fn is_calf_or_forearm_name(name: &str) -> bool {
    is_knee_bone_name(name) || is_elbow_bone_name(name)
}

fn is_hand_or_foot_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("hand")
        || lower.contains("wrist")
        || lower.contains("foot")
        || lower.contains("ankle")
}

fn is_tail_or_hair_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("tail") || lower.contains("ponytail") || lower.contains("hair")
}

fn is_secondary_appendage_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_tail_or_hair_name(&lower)
        || lower.starts_with("bone")
        || lower.contains("cloak")
        || lower.contains("cape")
        || lower.contains("cloth")
        || lower.contains("tummy")
}

fn is_distal_digit_bone(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("finger")
        || lower.contains("thumb")
        || lower.contains("toe")
        || lower.contains("nub")
}

fn is_origin_helper_bone(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("tag_origin")
}

fn apply_world_inv_inertia(q: [f32; 4], inv_i_local: [f32; 3], v_world: [f32; 3]) -> [f32; 3] {
    let v_local = quat_rotate_vec3(quat_conj(q), v_world);
    let scaled = [
        v_local[0] * inv_i_local[0],
        v_local[1] * inv_i_local[1],
        v_local[2] * inv_i_local[2],
    ];
    quat_rotate_vec3(q, scaled)
}

fn world_inv_inertia_quad(q: [f32; 4], inv_i_local: [f32; 3], u_world: [f32; 3]) -> f32 {
    let u_local = quat_rotate_vec3(quat_conj(q), u_world);
    u_local[0] * u_local[0] * inv_i_local[0]
        + u_local[1] * u_local[1] * inv_i_local[1]
        + u_local[2] * u_local[2] * inv_i_local[2]
}

fn apply_angular_delta(q: [f32; 4], dtheta: [f32; 3]) -> [f32; 4] {
    let len_sq = vec3_len_sq(dtheta);
    if len_sq < 1e-12 {
        return q;
    }
    if len_sq < 2.5e-3 {
        let dq = quat_mul([dtheta[0], dtheta[1], dtheta[2], 0.0], q);
        quat_normalize([
            q[0] + 0.5 * dq[0],
            q[1] + 0.5 * dq[1],
            q[2] + 0.5 * dq[2],
            q[3] + 0.5 * dq[3],
        ])
    } else {
        let angle = len_sq.sqrt();
        let (s, c) = (0.5 * angle).sin_cos();
        let k = s / angle;
        let q_step = [dtheta[0] * k, dtheta[1] * k, dtheta[2] * k, c];
        quat_normalize(quat_mul(q_step, q))
    }
}

fn quat_to_axis_angle(mut q: [f32; 4]) -> ([f32; 3], f32) {
    if q[3] < 0.0 {
        q = [-q[0], -q[1], -q[2], -q[3]];
    }
    let v_len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt();
    if v_len < 1e-6 {
        return ([0.0, 1.0, 0.0], 0.0);
    }
    let angle = 2.0 * v_len.atan2(q[3]);
    ([q[0] / v_len, q[1] / v_len, q[2] / v_len], angle)
}

fn project_perp_unit(v: [f32; 3], axis: [f32; 3]) -> [f32; 3] {
    let p = vec3_sub(v, vec3_scale(axis, vec3_dot(v, axis)));
    if vec3_len_sq(p) > 1e-8 {
        vec3_normalize(p)
    } else {
        any_orthogonal_unit(axis)
    }
}

fn clamp_ang_velocity(w: [f32; 3]) -> [f32; 3] {
    if !w[0].is_finite() || !w[1].is_finite() || !w[2].is_finite() {
        return [0.0; 3];
    }
    let speed_sq = vec3_len_sq(w);
    if speed_sq > MAX_PROP_ANG_SPEED * MAX_PROP_ANG_SPEED {
        vec3_scale(w, MAX_PROP_ANG_SPEED / speed_sq.sqrt())
    } else {
        w
    }
}

fn clamp_body_omega(w: [f32; 3]) -> [f32; 3] {
    if !w[0].is_finite() || !w[1].is_finite() || !w[2].is_finite() {
        return [0.0; 3];
    }
    let speed_sq = vec3_len_sq(w);
    if speed_sq > MAX_BODY_OMEGA * MAX_BODY_OMEGA {
        vec3_scale(w, MAX_BODY_OMEGA / speed_sq.sqrt())
    } else {
        w
    }
}

fn integrate_quat(q: [f32; 4], omega: [f32; 3], dt: f32) -> [f32; 4] {
    let half = 0.5 * dt;
    let dq = quat_mul([omega[0], omega[1], omega[2], 0.0], q);
    quat_normalize([
        q[0] + dq[0] * half,
        q[1] + dq[1] * half,
        q[2] + dq[2] * half,
        q[3] + dq[3] * half,
    ])
}

fn clamp_velocity(v: [f32; 3]) -> [f32; 3] {
    if !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite() {
        return [0.0; 3];
    }
    let speed_sq = vec3_len_sq(v);
    if speed_sq > MAX_BODY_SPEED * MAX_BODY_SPEED {
        vec3_scale(v, MAX_BODY_SPEED / speed_sq.sqrt())
    } else {
        v
    }
}

fn sanitize_up_normal(n: [f32; 3]) -> [f32; 3] {
    if !n[0].is_finite() || !n[1].is_finite() || !n[2].is_finite() {
        return [0.0, 1.0, 0.0];
    }
    let u = vec3_normalize(n);
    if vec3_len_sq(u) < 1e-6 || u[1] <= 0.0 {
        [0.0, 1.0, 0.0]
    } else {
        u
    }
}

fn vec3_add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn vec3_sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn vec3_scale(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

fn vec3_len_sq(v: [f32; 3]) -> f32 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

fn vec3_len(v: [f32; 3]) -> f32 {
    vec3_len_sq(v).sqrt()
}

fn vec3_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn any_orthogonal_unit(v: [f32; 3]) -> [f32; 3] {
    let ref_axis = if v[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    vec3_normalize(vec3_cross(v, ref_axis))
}

fn orthonormalize_basis(
    c0: [f32; 3],
    c1: [f32; 3],
    c2: [f32; 3],
) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let u0 = {
        let n = vec3_normalize(c0);
        if vec3_len_sq(n) < 1e-6 {
            [1.0, 0.0, 0.0]
        } else {
            n
        }
    };
    let c1_orth = vec3_sub(c1, vec3_scale(u0, vec3_dot(c1, u0)));
    let u1 = {
        let n = vec3_normalize(c1_orth);
        if vec3_len_sq(n) < 1e-6 {
            any_orthogonal_unit(u0)
        } else {
            n
        }
    };
    let u2 = vec3_normalize(vec3_cross(u0, u1));
    let _ = c2;
    (u0, u1, u2)
}

fn quat_conj(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn quat_rotate_vec3(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let qv = [q[0], q[1], q[2]];
    let t = vec3_scale(vec3_cross(qv, v), 2.0);
    vec3_add(vec3_add(v, vec3_scale(t, q[3])), vec3_cross(qv, t))
}

fn quat_from_mat3(c0: [f32; 3], c1: [f32; 3], c2: [f32; 3]) -> [f32; 4] {
    let m00 = c0[0];
    let m10 = c0[1];
    let m20 = c0[2];
    let m01 = c1[0];
    let m11 = c1[1];
    let m21 = c1[2];
    let m02 = c2[0];
    let m12 = c2[1];
    let m22 = c2[2];

    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    };
    quat_normalize(q)
}
