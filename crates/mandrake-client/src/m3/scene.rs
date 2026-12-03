use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_m3_render::shadow_map::M3StaticOccluderKey;
use mandrake_m3_render::tree_sway::{
    ExplosionWaveInput, ExplosionWaveSlice, ExplosionWaveTracker, TreeSwayInstance,
};
use mandrake_m3_render::{
    M3DetailRenderer, M3DynamicVertexBuffer, M3GroundMarkerDraw, M3GroundMarkerRenderer,
    M3InstanceBuffer, M3InstancedBatch, M3ModelRenderer, M3ModelUniforms, M3SelectionAnimState,
    M3SelectionRenderer, M3SelectionTeamKind, M3SelectionUnitDraw, M3ShadowMapRenderer,
    M3ShadowMapUniforms, M3StainDirtyCoalescer, M3TerrainStainSurface, M3WaterRenderer,
};
use mandrake_m3_sim::{M3ProjectileSnapshot, M3SimSnapshot};
use mandrake_render::{
    BillboardRenderer, LandscapeTexture, PointLight, RenderPipelineConfig, SceneUniforms,
    TerrainMesh, TerrainRenderer,
};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{LoliTag, M3ProjectileTag, M3UnitTag, TxstTag};
use mandrake_tag::media::MediaDefinition;
use mandrake_tag::mesh::MeshFog;
use mandrake_view::camera::Camera;
use mandrake_view::m3::{
    M3LocalLightParams, M3WaterParams, SkanPoseBlend, build_m3_detail_map, build_m3_landscape_rgba,
    build_m3_terrain_lightmap_rgba, extract_m3_water_textures, m3_bone_matrix_yup, m3_mat4_mul,
    m3_model_matrix_angles, m3_model_matrix_ypr, skan_animation_frame_count,
};
use mandrake_view::media::{MediaSurface, MediaWobble};
use tracing::{info, warn};

use crate::m3_hud::{M3HudGpu, M3HudState};
use crate::ui_scale::{UiFilter, UiScale};

use super::effects::{
    DynamicBoneEffect, DynamicEffectOwner, DynamicLpgrInput, DynamicLpgrKey, FootprintStamp,
    LpgrChainInfo, M3DynamicEffects, M3EffectSystem, M3FootprintTracker, M3GrspSystem,
    M3LightningSystem, M3ProjectileSprites, M3WeatherRain, TrackedProjectile, build_effect_system,
    mons_ambient_lpgr_tag, walk_lpgr_chain,
};
use super::map::{
    M3LocalLight, M3Map, SkmdCacheKey, collect_placed_models_and_lights, loli_flickers, tag_data,
};
use super::picking::monster_is_hidden_submerged_enemy;
use super::ragdoll::{M3RagdollManager, PendingVisualLpgr, RagdollResolve, VisualPropRenderItem};
use super::skmd::{
    BoneEffectTag, CachedSkmd, POSE_SUBFRAME_STEPS, PlacedModel, SkmdPoseKey, TxstBindGroupCache,
    interpolate_monster_transform, interpolate_projectile_transform, interpolate_skan_pose,
    load_skmd_gpu_cached, m3_fixed_to_world, quantize_pose_frame, transform_point,
};
use super::textures::{load_m3_ground_marker_renderer, load_m3_selection_renderer};

pub(super) const BASE_MODEL_CULL_RADIUS: f32 = 40.0;
pub(super) const TINY_PROJECTILE_SHADOW_MIN_RADIUS: f32 = 0.05;
pub(super) const RESTING_DEBRIS_SHADOW_MIN_RADIUS: f32 = 0.75;

#[derive(Clone, Copy, Debug)]
pub(super) struct Frustum {
    planes: [[f32; 4]; 6],
}

impl Frustum {
    pub(super) fn from_view_proj(m: [[f32; 4]; 4]) -> Self {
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
    pub(super) fn intersects_sphere(&self, center: [f32; 3], radius: f32) -> bool {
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
pub(super) struct LocalBounds {
    pub(super) center: [f32; 3],
    pub(super) mesh_radius: f32,
    pub(super) origin_radius: f32,
}

#[inline]
fn transform_point_mat4(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

#[inline]
fn mat4_max_scale(m: &[[f32; 4]; 4]) -> f32 {
    let sx = m[0][0] * m[0][0] + m[0][1] * m[0][1] + m[0][2] * m[0][2];
    let sy = m[1][0] * m[1][0] + m[1][1] * m[1][1] + m[1][2] * m[1][2];
    let sz = m[2][0] * m[2][0] + m[2][1] * m[2][1] + m[2][2] * m[2][2];
    sx.max(sy).max(sz).sqrt()
}

#[inline]
pub(super) fn projectile_casts_shadow(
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

pub(super) type UnitTeamColors = (Option<[u8; 3]>, Option<[u8; 3]>);

pub(super) const POSE_BLEND_STEPS: u8 = 8;
pub(super) const MAX_BLENDED_POSE_CACHE: usize = 256;
pub(super) const BLENDED_POSE_STALE_FRAMES: u64 = 16;
pub(super) const TREE_SWAY_BONE_EPS: f32 = 5e-4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct BlendedPoseKey {
    pub(super) skmd_idx: usize,
    pub(super) part_idx: usize,
    pub(super) anim_index: usize,
    pub(super) q_frame: u32,
    pub(super) prev_anim: usize,
    pub(super) prev_frame: usize,
    pub(super) q_blend: u8,
}

pub(super) struct CachedBlendedPose {
    pub(super) verts: Vec<mandrake_view::model::ModelVertex>,
    pub(super) bones: Vec<[[f32; 4]; 4]>,
    pub(super) last_used_frame: u64,
    pub(super) version: u64,
}

pub(super) struct CachedTreeSway {
    pub(super) skmd_idx: usize,
    pub(super) part_idx: usize,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) z: i32,
    pub(super) facing: u16,
    pub(super) instance: TreeSwayInstance,
    pub(super) cached_verts: Vec<mandrake_view::model::ModelVertex>,
    pub(super) cached_bones: Vec<[[f32; 4]; 4]>,
    pub(super) cached_tick: Option<u32>,
    pub(super) cached_q_alpha: u8,
    pub(super) version: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DynamicArenaEntryId {
    SwayTree { object_index: usize, version: u64 },
    BlendedPose { key: BlendedPoseKey, version: u64 },
    Ragdoll { version: u64 },
}

pub(super) fn bones_within_eps(a: &[[[f32; 4]; 4]], b: &[[[f32; 4]; 4]], eps: f32) -> bool {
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
pub(super) enum PoseBufferRef {
    Cached(SkmdPoseKey),
    DynamicArena(u64),
}

#[derive(Clone, Copy)]
pub(super) struct VisibleModelEntry {
    pub(super) skmd_idx: usize,
    pub(super) part_idx: usize,
    pub(super) pose_ref: PoseBufferRef,
    pub(super) alpha_tested: bool,
    pub(super) uniforms: M3ModelUniforms,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct InstancedBatchSpec {
    pub(super) skmd_idx: usize,
    pub(super) part_idx: usize,
    pub(super) pose_ref: PoseBufferRef,
    pub(super) start: u32,
    pub(super) end: u32,
}

#[derive(Clone, Copy)]
pub(super) struct CachedSceneryTransform {
    pub(super) object_index: usize,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) z: i32,
    pub(super) facing: u16,
    pub(super) pitch: i16,
    pub(super) roll: i16,
    pub(super) scale: i16,
    pub(super) skmd_tag: FourCC,
    pub(super) skmd_part: i16,
    pub(super) sway: bool,
    pub(super) animated_or_attached: bool,
    pub(super) skmd_idx: usize,
    pub(super) part_idx: usize,
    pub(super) alpha_tested: bool,
    pub(super) has_lpgr_attachments: bool,
    pub(super) world_pos: [f32; 3],
    pub(super) bound_center: [f32; 3],
    pub(super) bound_radius: f32,
    pub(super) uniforms: M3ModelUniforms,
}

#[derive(Clone, Copy)]
pub(super) struct CachedProjectileTransform {
    pub(super) object_generation: u32,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) z: i32,
    pub(super) facing: u16,
    pub(super) pitch: i16,
    pub(super) roll: i16,
    pub(super) scale: i16,
    pub(super) skmd_tag: FourCC,
    pub(super) skmd_part: u16,
    pub(super) unit_tag: Option<FourCC>,
    pub(super) skelmodel_id: u64,
    pub(super) stable_tick: u32,
    pub(super) skmd_idx: usize,
    pub(super) part_idx: usize,
    pub(super) alpha_tested: bool,
    pub(super) has_lpgr_attachments: bool,
    pub(super) has_skmd_attachments: bool,
    pub(super) world_pos: [f32; 3],
    pub(super) yaw: f32,
    pub(super) pitch_rad: f32,
    pub(super) roll_rad: f32,
    pub(super) scale_f: f32,
    pub(super) bound_radius: f32,
    pub(super) casts_shadow: bool,
    pub(super) uniforms: M3ModelUniforms,
    pub(super) primary_color: Option<[u8; 3]>,
    pub(super) secondary_color: Option<[u8; 3]>,
}

pub(super) fn pack_instanced_batches(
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
pub(super) type StaticAttachmentEntry = (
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
pub(super) type LpgrLightEntry = (
    (DynamicEffectOwner, FourCC, usize),
    [f32; 3],
    f32,
    f32,
    std::sync::Arc<LpgrChainInfo>,
);
pub(super) type DetachedLightEntry = ([f32; 3], f32, f32, FourCC, f32);

pub(super) fn flicker_multiplier(t_sec: f32, phase: f32) -> f32 {
    0.92 + 0.08 * (t_sec * 11.0 + phase * 2.7).sin() + 0.05 * (t_sec * 19.0 + phase * 5.3).cos()
}

pub(super) fn light_sort_key(pl: &PointLight, cam_target: [f32; 3]) -> f32 {
    ((pl.pos[0] - cam_target[0]).powi(2) + (pl.pos[2] - cam_target[2]).powi(2)).sqrt() - pl.pos[3]
}

const MESH_ENVMAP_TXST_OFFSET: usize = 0x208;
const DEFAULT_ENVMAP_TXST: FourCC = FourCC(*b"chro");

pub(super) fn load_m3_mesh_envmap_rgba(
    archive: &TagArchive,
    mesh_id: FourCC,
) -> Option<(u32, u32, Vec<u8>)> {
    let mesh_env_id = tag_data(archive, b"mesh", mesh_id).and_then(|raw| {
        let bytes: [u8; 4] = raw
            .get(MESH_ENVMAP_TXST_OFFSET..MESH_ENVMAP_TXST_OFFSET + 4)?
            .try_into()
            .ok()?;
        if bytes == [0xff; 4] || bytes == [0; 4] {
            None
        } else {
            Some(FourCC(bytes))
        }
    });
    let decode = |id: FourCC| -> Option<(u32, u32, Vec<u8>)> {
        let data = tag_data(archive, b"txst", id)?;
        let txst = TxstTag::from_bytes(&data).ok()?;
        let tex = txst.stacks.first()?.textures.first()?;
        let rgba = tex.decode_rgba().ok()?;
        Some((u32::from(tex.width), u32::from(tex.height), rgba))
    };
    mesh_env_id
        .and_then(decode)
        .or_else(|| decode(DEFAULT_ENVMAP_TXST))
}

fn attached_child_world_matrices(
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
pub(super) struct UnitSelectionExtra {
    mana_fraction: Option<f32>,
    floats: bool,
    alive: bool,
    skmd_tag: Option<FourCC>,
    skmd_part: u16,
}

fn parse_skmd_selection_bounds(data: &[u8]) -> Vec<(f32, f32)> {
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

pub(super) struct M3GpuScene {
    pub(super) terrain_renderer: TerrainRenderer,
    pub(super) m3_detail: Option<M3DetailRenderer>,
    pub(super) m3_model_renderer: M3ModelRenderer,
    pub(super) shadow_map: M3ShadowMapRenderer,
    pub(super) water: Option<M3WaterRenderer>,
    pub(super) lowered_terrain_vb: Option<wgpu::Buffer>,
    pub(super) lowered_terrain_verts: Option<Vec<mandrake_render::TerrainVertex>>,
    pub(super) applied_mesh_height_epoch: u64,
    pub(super) billboard_renderer: BillboardRenderer,
    pub(super) terrain_mesh: TerrainMesh,
    pub(super) landscape_tex: Option<LandscapeTexture>,
    pub(super) terrain_stains: Option<M3TerrainStainSurface>,
    pub(super) stain_txst_cache: HashMap<FourCC, Vec<(u32, u32, Vec<u8>)>>,
    pub(super) painted_blood_marks: usize,
    pub(super) painted_ground_stains: usize,
    pub(super) footprint_tracker: M3FootprintTracker,
    pub(super) scratch_footprints: Vec<FootprintStamp>,
    pub(super) scratch_stain_dirty: Vec<mandrake_view::landscape::PixelRect>,
    pub(super) stain_coalescer: M3StainDirtyCoalescer,
    pub(super) render_frame_id: u64,
    pub(super) txst_bind_group_cache: TxstBindGroupCache,
    pub(super) skmd_cache: Vec<CachedSkmd>,
    pub(super) skmd_part_bounds: Vec<Vec<Option<LocalBounds>>>,
    pub(super) skmd_indices: HashMap<SkmdCacheKey, Option<usize>>,
    pub(super) unit_colors: HashMap<FourCC, UnitTeamColors>,
    pub(super) mons_ambient_lpgr: HashMap<FourCC, Option<FourCC>>,
    pub(super) loli_cache: HashMap<FourCC, Option<(M3LocalLightParams, bool)>>,
    pub(super) lpgr_cache: HashMap<FourCC, std::sync::Arc<LpgrChainInfo>>,
    pub(super) extinguished_lpgrs: std::collections::HashSet<DynamicLpgrKey>,
    pub(super) last_lpgr_tick: u32,
    pub(super) last_lpgr_spawn_id: u64,
    pub(super) proj_contrail_lpgr: HashMap<FourCC, Option<FourCC>>,
    pub(super) proj_detonation_lpgr: HashMap<FourCC, Option<FourCC>>,
    pub(super) active_projectiles: HashMap<usize, TrackedProjectile>,
    pub(super) scratch_next_projectiles: HashMap<usize, TrackedProjectile>,
    pub(super) next_detached_seed: u32,
    pub(super) placed_models: Vec<PlacedModel>,
    pub(super) static_instance_buffer: M3InstanceBuffer,
    pub(super) static_occluder_instance_buffer: M3InstanceBuffer,
    pub(super) dynamic_instance_buffer: M3InstanceBuffer,
    pub(super) uploaded_static_uniforms: Vec<M3ModelUniforms>,
    pub(super) uploaded_static_occluder_uniforms: Vec<M3ModelUniforms>,
    pub(super) uploaded_static_occluder_specs: Vec<InstancedBatchSpec>,
    pub(super) static_occluder_manifest_epoch: u64,
    pub(super) static_upload_count: u64,
    pub(super) scenery_transform_cache: Vec<Option<CachedSceneryTransform>>,
    pub(super) proj_transform_cache: Vec<Option<CachedProjectileTransform>>,
    pub(super) dynamic_vertex_buffer: M3DynamicVertexBuffer,
    pub(super) blended_pose_cache: HashMap<BlendedPoseKey, CachedBlendedPose>,
    pub(super) frame_blended_slices: HashMap<BlendedPoseKey, u64>,
    pub(super) scratch_arena_manifest: Vec<DynamicArenaEntryId>,
    pub(super) uploaded_arena_manifest: Vec<DynamicArenaEntryId>,
    pub(super) next_arena_version: u64,
    pub(super) pose_cache_hits: u64,
    pub(super) pose_cache_misses: u64,
    pub(super) tree_sway_cache_hits: u64,
    pub(super) tree_sway_cache_misses: u64,
    pub(super) scratch_verts: Vec<mandrake_view::model::ModelVertex>,
    pub(super) scratch_bones: Vec<[[f32; 4]; 4]>,
    pub(super) scratch_skan_world: Vec<[[f32; 4]; 4]>,
    pub(super) scratch_qv: Vec<[f32; 4]>,
    pub(super) prev_proj_lookup: HashMap<usize, usize>,
    pub(super) prev_proj_lookup_key: Option<(u32, usize)>,
    pub(super) scratch_candidate_lights: Vec<(f32, PointLight)>,
    pub(super) scratch_visible_scenery: Vec<VisibleModelEntry>,
    pub(super) scratch_shadow_static: Vec<VisibleModelEntry>,
    pub(super) scratch_visible_dynamic: Vec<VisibleModelEntry>,
    pub(super) scratch_shadow_dynamic: Vec<VisibleModelEntry>,
    pub(super) scratch_visible_translucent: Vec<VisibleModelEntry>,
    pub(super) scratch_static_uniforms: Vec<M3ModelUniforms>,
    pub(super) scratch_static_occluder_uniforms: Vec<M3ModelUniforms>,
    pub(super) scratch_dynamic_uniforms: Vec<M3ModelUniforms>,
    pub(super) scratch_static_batch_specs: Vec<InstancedBatchSpec>,
    pub(super) scratch_static_occluder_batch_specs: Vec<InstancedBatchSpec>,
    pub(super) scratch_dynamic_batch_specs: Vec<InstancedBatchSpec>,
    pub(super) scratch_shadow_dynamic_batch_specs: Vec<InstancedBatchSpec>,
    pub(super) scratch_translucent_batch_specs: Vec<InstancedBatchSpec>,
    pub(super) scratch_dynamic_lpgrs: Vec<DynamicBoneEffect>,
    pub(super) scratch_static_attachments: Vec<StaticAttachmentEntry>,
    pub(super) scratch_dynamic_emitters: Vec<DynamicLpgrInput>,
    pub(super) scratch_lpgr_lights: Vec<LpgrLightEntry>,
    pub(super) scratch_detached_lights: Vec<DetachedLightEntry>,
    pub(super) scratch_visual_props: Vec<VisualPropRenderItem>,
    pub(super) scratch_pending_visual_lpgrs: Vec<PendingVisualLpgr>,
    pub(super) scratch_spawned_lpgr_tags: Vec<FourCC>,
    pub(super) scratch_unit_selection_extras: Vec<UnitSelectionExtra>,
    pub(super) skmd_selection_bounds: HashMap<FourCC, Vec<(f32, f32)>>,
    pub(super) mons_selection_skmd: HashMap<FourCC, Option<FourCC>>,
    pub(super) scratch_selection_units: Vec<M3SelectionUnitDraw>,
    pub(super) target_object_highlight: Option<M3SelectionUnitDraw>,
    pub(super) show_all_status_bars: bool,
    pub(super) tree_sway: HashMap<usize, CachedTreeSway>,
    pub(super) explosion_tracker: ExplosionWaveTracker,
    pub(super) last_sway_tick: Option<u32>,
    pub(super) scratch_sway_inputs: Vec<ExplosionWaveInput>,
    pub(super) scratch_sway_waves: Vec<ExplosionWaveSlice>,
    pub(super) local_lights: Vec<M3LocalLight>,
    pub(super) effects: Option<M3EffectSystem>,
    pub(super) dynamic_effects: M3DynamicEffects,
    pub(super) proj_sprites: M3ProjectileSprites,
    pub(super) lightning: Option<M3LightningSystem>,
    pub(super) ground_markers: Option<M3GroundMarkerRenderer>,
    pub(super) selection_rings: Option<M3SelectionRenderer>,
    pub(super) scen_count: usize,
    pub(super) unit_count: usize,
    pub(super) grsp: Option<M3GrspSystem>,
    pub(super) weather_rain: Option<M3WeatherRain>,
    pub(super) hud: M3HudGpu,
    pub(super) fog: MeshFog,
    pub(super) clear_color: wgpu::Color,
}

impl M3GpuScene {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &M3Map,
        scene_format: wgpu::TextureFormat,
        interface_format: wgpu::TextureFormat,
        size: (u32, u32),
        live_sim: bool,
    ) -> Self {
        let config = RenderPipelineConfig {
            width: size.0,
            height: size.1,
            target_format: scene_format,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        };

        let terrain_renderer = TerrainRenderer::new(device, queue, &config);
        let mut m3_model_renderer = M3ModelRenderer::new(
            device,
            queue,
            &terrain_renderer.uniform_bind_group_layout,
            &config,
        );
        let billboard_renderer = BillboardRenderer::new(
            device,
            queue,
            &RenderPipelineConfig {
                target_format: interface_format,
                ..config.clone()
            },
        );

        let medi_def = map.mesh.media_tag.and_then(|id| {
            let raw = tag_data(&map.archive, b"medi", id)?;
            let def = MediaDefinition::from_bytes(id, &raw).ok()?;
            let surface = MediaSurface {
                mesh_flags: 0,
                wobble: MediaWobble::from_media_bytes(&raw),
            };
            let water_params = M3WaterParams::from_medi_bytes(&raw).unwrap_or_default();
            Some((def, surface, water_params))
        });
        let terrain_mesh = TerrainMesh::from_mesh_tag(
            device,
            &map.mesh.mesh,
            1.0,
            medi_def.as_ref().map(|(_, s, _)| *s),
            None,
        );

        let water = if terrain_mesh.num_media_indices > 0 {
            medi_def
                .as_ref()
                .and_then(|(def, _, water_params)| {
                    let txst_id = def.collection_reference?;
                    let data = tag_data(&map.archive, b"txst", txst_id)?;
                    let txst = TxstTag::from_bytes(&data).ok()?;
                    let textures = extract_m3_water_textures(&txst);
                    textures[0].as_ref()?;
                    Some((*water_params, textures))
                })
                .map(|(water_params, textures)| {
                    let renderer = M3WaterRenderer::new(
                        device,
                        queue,
                        &terrain_renderer.uniform_bind_group_layout,
                        &RenderPipelineConfig {
                            target_format: interface_format,
                            ..config.clone()
                        },
                        &map.mesh.mesh,
                        &map.light,
                        &water_params,
                        &textures,
                    );
                    let layer_count = textures.iter().filter(|t| t.is_some()).count();
                    info!(
                        "Myth III: water surface enabled ({} indices, {} txst layers)",
                        renderer.num_indices, layer_count
                    );
                    renderer
                })
        } else {
            None
        };

        let lowered_terrain_vb =
            if water.is_some() || M3WaterRenderer::mesh_has_render_height_offsets(&map.mesh.mesh) {
                Some(M3WaterRenderer::create_lowered_terrain_buffer(
                    device,
                    &terrain_mesh,
                    &map.mesh.mesh,
                ))
            } else {
                None
            };

        let terrain_txst = map
            .mesh
            .terrain_txst
            .and_then(|id| tag_data(&map.archive, b"txst", id))
            .and_then(|d| TxstTag::from_bytes(&d).ok());
        let landscape_rgba = terrain_txst
            .as_ref()
            .and_then(|txst| build_m3_landscape_rgba(&map.mesh.mesh, txst, None));
        let landscape_tex = landscape_rgba.as_ref().map(|(w, h, rgba)| {
            terrain_renderer.create_landscape_texture(device, queue, *w, *h, rgba)
        });
        if landscape_tex.is_none() {
            warn!(
                "Myth III: failed to build terrain texture from txst {:?}",
                map.mesh.terrain_txst
            );
        }

        let hud = M3HudGpu::new(
            device,
            queue,
            &map.archive,
            &map.mesh,
            landscape_rgba
                .as_ref()
                .map(|(w, h, b)| (*w, *h, b.as_slice())),
            interface_format,
        );

        let m3_detail = terrain_txst.as_ref().and_then(|t_txst| {
            let detail_id = map.mesh.detail_txst?;
            let d_bytes = tag_data(&map.archive, b"txst", detail_id)?;
            let d_txst = TxstTag::from_bytes(&d_bytes).ok()?;
            build_m3_detail_map(&map.mesh.mesh, t_txst, &d_txst)
        });
        if let Some(detail) = m3_detail.as_ref() {
            info!(
                "Myth III: {} detail layers ({}x{} masks) from txst {:?}",
                detail.layers.len(),
                detail.mask_width,
                detail.mask_height,
                map.mesh.detail_txst,
            );
        }
        let (lm_w, lm_h, lm_rgba) = build_m3_terrain_lightmap_rgba(&map.mesh.mesh, &map.light);
        let m3_detail = Some(M3DetailRenderer::new(
            device,
            queue,
            &terrain_renderer,
            m3_detail.as_ref(),
            (lm_w, lm_h, &lm_rgba),
        ));

        m3_model_renderer.update_light(queue, &map.light);
        if let Some((ew, eh, ergba)) = load_m3_mesh_envmap_rgba(&map.archive, map.mesh.mesh.mesh_id)
        {
            m3_model_renderer.set_envmap(device, queue, ew, eh, &ergba);
        }

        let (
            skmd_cache,
            skmd_indices,
            placed_models,
            local_lights,
            raw_emitters,
            scen_count,
            unit_count,
        ) = collect_placed_models_and_lights(map, device, queue, &m3_model_renderer, !live_sim);

        let shadow_map = M3ShadowMapRenderer::new(
            device,
            &terrain_renderer.uniform_bind_group_layout,
            &m3_model_renderer,
            &config,
        );

        let effects = build_effect_system(
            &map.archive,
            &map.mesh.mesh,
            &raw_emitters,
            device,
            queue,
            &billboard_renderer,
        );

        let grsp = M3GrspSystem::new(map, device, queue, &billboard_renderer);
        let weather_rain = M3WeatherRain::new(map, device, queue, &billboard_renderer);
        let overlay_pipeline_config = RenderPipelineConfig {
            target_format: interface_format,
            ..config.clone()
        };
        let ground_markers = load_m3_ground_marker_renderer(
            &map.archive,
            device,
            queue,
            &terrain_renderer.uniform_bind_group_layout,
            &overlay_pipeline_config,
        );
        let selection_rings = load_m3_selection_renderer(
            &map.archive,
            device,
            queue,
            &terrain_renderer.uniform_bind_group_layout,
            &overlay_pipeline_config,
        );
        let lightning = M3LightningSystem::new(
            &map.archive,
            device,
            queue,
            &terrain_renderer.uniform_bind_group_layout,
            &overlay_pipeline_config,
        );

        let clear_color = wgpu::Color {
            r: f64::from(map.light.shadow_color[0]),
            g: f64::from(map.light.shadow_color[1]),
            b: f64::from(map.light.shadow_color[2]),
            a: 1.0,
        };

        let terrain_stains = landscape_rgba.map(|(w, h, rgba)| {
            M3TerrainStainSurface::new(
                w,
                h,
                map.mesh.mesh.cell_width,
                map.mesh.mesh.cell_height,
                rgba,
            )
        });

        Self {
            terrain_renderer,
            m3_detail,
            m3_model_renderer,
            shadow_map,
            water,
            lowered_terrain_vb,
            lowered_terrain_verts: None,
            applied_mesh_height_epoch: 0,
            billboard_renderer,
            terrain_mesh,
            landscape_tex,
            terrain_stains,
            stain_txst_cache: HashMap::new(),
            painted_blood_marks: 0,
            painted_ground_stains: 0,
            footprint_tracker: M3FootprintTracker::default(),
            scratch_footprints: Vec::new(),
            scratch_stain_dirty: Vec::new(),
            stain_coalescer: M3StainDirtyCoalescer::default(),
            render_frame_id: 0,
            txst_bind_group_cache: TxstBindGroupCache::default(),
            skmd_cache,
            skmd_part_bounds: Vec::new(),
            skmd_indices,
            unit_colors: HashMap::new(),
            mons_ambient_lpgr: HashMap::new(),
            loli_cache: HashMap::new(),
            lpgr_cache: HashMap::new(),
            extinguished_lpgrs: std::collections::HashSet::new(),
            last_lpgr_tick: 0,
            last_lpgr_spawn_id: 0,
            proj_contrail_lpgr: HashMap::new(),
            proj_detonation_lpgr: HashMap::new(),
            active_projectiles: HashMap::new(),
            scratch_next_projectiles: HashMap::new(),
            next_detached_seed: 1,
            placed_models,
            static_instance_buffer: M3InstanceBuffer::new(
                device,
                256,
                "M3 Static Model Instance Buffer",
            ),
            static_occluder_instance_buffer: M3InstanceBuffer::new(
                device,
                256,
                "M3 Static Occluder Instance Buffer",
            ),
            dynamic_instance_buffer: M3InstanceBuffer::new(
                device,
                256,
                "M3 Dynamic Model Instance Buffer",
            ),
            uploaded_static_uniforms: Vec::new(),
            uploaded_static_occluder_uniforms: Vec::new(),
            uploaded_static_occluder_specs: Vec::new(),
            static_occluder_manifest_epoch: 0,
            static_upload_count: 0,
            scenery_transform_cache: Vec::new(),
            proj_transform_cache: Vec::new(),
            dynamic_vertex_buffer: M3DynamicVertexBuffer::new(
                device,
                4096,
                "M3 Dynamic Model Vertex Arena",
            ),
            blended_pose_cache: HashMap::new(),
            frame_blended_slices: HashMap::new(),
            scratch_arena_manifest: Vec::new(),
            uploaded_arena_manifest: Vec::new(),
            next_arena_version: 0,
            pose_cache_hits: 0,
            pose_cache_misses: 0,
            tree_sway_cache_hits: 0,
            tree_sway_cache_misses: 0,
            scratch_verts: Vec::new(),
            scratch_bones: Vec::new(),
            scratch_skan_world: Vec::new(),
            scratch_qv: Vec::new(),
            prev_proj_lookup: HashMap::new(),
            prev_proj_lookup_key: None,
            scratch_candidate_lights: Vec::new(),
            scratch_visible_scenery: Vec::new(),
            scratch_shadow_static: Vec::new(),
            scratch_visible_dynamic: Vec::new(),
            scratch_shadow_dynamic: Vec::new(),
            scratch_visible_translucent: Vec::new(),
            scratch_static_uniforms: Vec::new(),
            scratch_static_occluder_uniforms: Vec::new(),
            scratch_dynamic_uniforms: Vec::new(),
            scratch_static_batch_specs: Vec::new(),
            scratch_static_occluder_batch_specs: Vec::new(),
            scratch_dynamic_batch_specs: Vec::new(),
            scratch_shadow_dynamic_batch_specs: Vec::new(),
            scratch_translucent_batch_specs: Vec::new(),
            scratch_dynamic_lpgrs: Vec::new(),
            scratch_static_attachments: Vec::new(),
            scratch_dynamic_emitters: Vec::new(),
            scratch_lpgr_lights: Vec::new(),
            scratch_detached_lights: Vec::new(),
            scratch_visual_props: Vec::new(),
            scratch_pending_visual_lpgrs: Vec::new(),
            scratch_spawned_lpgr_tags: Vec::new(),
            scratch_unit_selection_extras: Vec::new(),
            skmd_selection_bounds: HashMap::new(),
            mons_selection_skmd: HashMap::new(),
            scratch_selection_units: Vec::new(),
            target_object_highlight: None,
            show_all_status_bars: false,
            tree_sway: HashMap::new(),
            explosion_tracker: ExplosionWaveTracker::default(),
            last_sway_tick: None,
            scratch_sway_inputs: Vec::new(),
            scratch_sway_waves: Vec::new(),
            local_lights,
            effects,
            dynamic_effects: M3DynamicEffects::new(),
            proj_sprites: M3ProjectileSprites::new(),
            lightning,
            ground_markers,
            selection_rings,
            scen_count,
            unit_count,
            grsp,
            weather_rain,
            hud,
            // The original Myth III renderer does not apply the legacy mesh header fog fields.
            fog: MeshFog::default(),
            clear_color,
        }
    }

    pub(super) fn grsp_count(&self) -> u32 {
        self.grsp.as_ref().map_or(0, |g| g.instances_buf.count)
    }

    pub(super) fn unit_team_colors(
        &mut self,
        archive: &TagArchive,
        unit_tag: FourCC,
    ) -> (Option<[u8; 3]>, Option<[u8; 3]>) {
        *self.unit_colors.entry(unit_tag).or_insert_with(|| {
            tag_data(archive, b"unit", unit_tag)
                .and_then(|raw| M3UnitTag::from_bytes(&raw).ok())
                .map_or((None, None), |u| (u.primary_color, u.secondary_color))
        })
    }

    pub(super) fn resolve_mons_ambient_lpgr(
        &mut self,
        archive: &TagArchive,
        mons_tag: FourCC,
    ) -> Option<FourCC> {
        *self
            .mons_ambient_lpgr
            .entry(mons_tag)
            .or_insert_with(|| mons_ambient_lpgr_tag(archive, mons_tag))
    }

    pub(super) fn resolve_proj_contrail_lpgr(
        &mut self,
        archive: &TagArchive,
        proj_tag: FourCC,
    ) -> Option<FourCC> {
        *self.proj_contrail_lpgr.entry(proj_tag).or_insert_with(|| {
            let raw = tag_data(archive, b"proj", proj_tag)?;
            let def = M3ProjectileTag::from_bytes(proj_tag, &raw).ok()?;
            let lpgr_id = def.local_proj_group?;
            archive
                .find_tag_by_id(FourCC::new(*b"lpgr"), lpgr_id)
                .map(|_| lpgr_id)
        })
    }

    pub(super) fn resolve_proj_detonation_lpgr(
        &mut self,
        archive: &TagArchive,
        proj_tag: FourCC,
    ) -> Option<FourCC> {
        *self
            .proj_detonation_lpgr
            .entry(proj_tag)
            .or_insert_with(|| {
                let raw = tag_data(archive, b"proj", proj_tag)?;
                let def = M3ProjectileTag::from_bytes(proj_tag, &raw).ok()?;
                let prgr_id = def.detonation_group?;
                let prgr_raw = tag_data(archive, b"prgr", prgr_id)?;
                let prgr = mandrake_tag::projectile::ProjectileGroupDefinition::from_bytes(
                    prgr_id, &prgr_raw,
                )
                .ok()?;
                let lpgr_id = prgr.local_group?;
                archive
                    .find_tag_by_id(FourCC::new(*b"lpgr"), lpgr_id)
                    .map(|_| lpgr_id)
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure_skmd(
        &mut self,
        archive: &TagArchive,
        skmd_id: FourCC,
        preferred_state: &str,
        primary_color: Option<[u8; 3]>,
        secondary_color: Option<[u8; 3]>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Option<usize> {
        let (pcol, scol) = self.txst_bind_group_cache.canonical_colors(
            archive,
            skmd_id,
            primary_color,
            secondary_color,
        );
        let key = (skmd_id, pcol, scol);
        if let Some(&cached) = self.skmd_indices.get(&key) {
            return cached;
        }
        let loaded = load_skmd_gpu_cached(
            archive,
            skmd_id,
            preferred_state,
            pcol,
            scol,
            device,
            queue,
            &self.m3_model_renderer,
            &mut self.txst_bind_group_cache,
        )
        .map(|gpu| {
            let idx = self.skmd_cache.len();
            self.skmd_cache.push(gpu);
            idx
        });
        self.skmd_indices.insert(key, loaded);
        loaded
    }

    fn prewarm_lpgr_chain(&mut self, archive: &TagArchive, lpgr_id: FourCC) {
        let chain = std::sync::Arc::clone(
            self.lpgr_cache
                .entry(lpgr_id)
                .or_insert_with(|| std::sync::Arc::new(walk_lpgr_chain(archive, lpgr_id))),
        );
        for desc in &chain.sprites {
            self.dynamic_effects.ensure_spri(archive, desc.sprite_tag);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prewarm_skmd_recursive(
        &mut self,
        archive: &TagArchive,
        skmd_id: FourCC,
        preferred_state: &str,
        primary_color: Option<[u8; 3]>,
        secondary_color: Option<[u8; 3]>,
        depth: usize,
        visited: &mut std::collections::HashSet<SkmdCacheKey>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        if depth >= 4 {
            return;
        }
        let (pcol, scol) = self.txst_bind_group_cache.canonical_colors(
            archive,
            skmd_id,
            primary_color,
            secondary_color,
        );
        if !visited.insert((skmd_id, pcol, scol)) {
            return;
        }
        let Some(skmd_idx) =
            self.ensure_skmd(archive, skmd_id, preferred_state, pcol, scol, device, queue)
        else {
            return;
        };
        let mut child_skmds: Vec<FourCC> = Vec::new();
        let mut child_lpgrs: Vec<FourCC> = Vec::new();
        if let Some(cached) = self.skmd_cache.get(skmd_idx) {
            for att in &cached.attachments {
                if let BoneEffectTag::Lpgr(id) = att.tag {
                    child_lpgrs.push(id);
                }
            }
            for part in &cached.parts {
                for &(_, child_id) in &part.skmd_attachments {
                    child_skmds.push(child_id);
                }
                for &(_, eff_tag) in &part.lpgr_attachments {
                    if let BoneEffectTag::Lpgr(id) = eff_tag {
                        child_lpgrs.push(id);
                    }
                }
            }
        }
        for lpgr_id in child_lpgrs {
            self.prewarm_lpgr_chain(archive, lpgr_id);
        }
        for child_id in child_skmds {
            self.prewarm_skmd_recursive(
                archive,
                child_id,
                "idle",
                pcol,
                scol,
                depth + 1,
                visited,
                device,
                queue,
            );
        }
    }

    pub(super) fn prewarm_sim_assets(
        &mut self,
        map: &M3Map,
        sim: &mandrake_m3_sim::M3Sim,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        let mut visited: std::collections::HashSet<SkmdCacheKey> = std::collections::HashSet::new();

        for unit in sim.data.unit_defs.values() {
            if let Some(mons) = sim.data.monster_defs.get(&unit.monster_tag)
                && let Some(skmd_id) = mons.skmd_tag
            {
                self.prewarm_skmd_recursive(
                    &map.archive,
                    skmd_id,
                    "idle",
                    unit.primary_color,
                    unit.secondary_color,
                    0,
                    &mut visited,
                    device,
                    queue,
                );
            }
            if let Some(lpgr_id) = self.resolve_mons_ambient_lpgr(&map.archive, unit.monster_tag) {
                self.prewarm_lpgr_chain(&map.archive, lpgr_id);
            }
        }

        for &skmd_id in sim.data.skmd_defs.keys() {
            self.prewarm_skmd_recursive(
                &map.archive,
                skmd_id,
                "",
                None,
                None,
                0,
                &mut visited,
                device,
                queue,
            );
        }

        for proj in sim.data.proj_defs.values() {
            if let Some(spri_id) = proj.tag.contrail_or_sprite_tag {
                self.proj_sprites.ensure_spri(&map.archive, spri_id);
            }
            if let Some(lpgr_id) = proj.tag.local_proj_group {
                self.prewarm_lpgr_chain(&map.archive, lpgr_id);
            }
        }
        for prgr in sim.data.prgr_defs.values() {
            if let Some(lpgr_id) = prgr.local_group {
                self.prewarm_lpgr_chain(&map.archive, lpgr_id);
            }
        }

        self.dynamic_effects
            .flush_atlas(device, queue, &self.billboard_renderer);
        self.proj_sprites
            .flush_atlas(device, queue, &self.billboard_renderer);
    }

    pub(super) fn ensure_part_bounds(&mut self, skmd_idx: usize, part_idx: usize) -> LocalBounds {
        if self.skmd_part_bounds.len() <= skmd_idx {
            self.skmd_part_bounds.resize_with(skmd_idx + 1, Vec::new);
        }
        let parts_bounds = &mut self.skmd_part_bounds[skmd_idx];
        if parts_bounds.len() <= part_idx {
            parts_bounds.resize(part_idx + 1, None);
        }
        if let Some(bounds) = parts_bounds[part_idx] {
            return bounds;
        }
        let bounds = {
            let cached = &self.skmd_cache[skmd_idx];
            if let Some(part) = cached.parts.get(part_idx) {
                let mut min_p = [f32::INFINITY; 3];
                let mut max_p = [f32::NEG_INFINITY; 3];
                let mut any = false;
                let mut expand = |p: [f32; 3]| {
                    any = true;
                    for a in 0..3 {
                        min_p[a] = min_p[a].min(p[a]);
                        max_p[a] = max_p[a].max(p[a]);
                    }
                };
                part.prepared.skin_from_bones_zup_into(
                    part.prepared.bind_world(),
                    &mut self.scratch_verts,
                    &mut self.scratch_qv,
                );
                for v in &self.scratch_verts {
                    expand(v.position);
                }
                if let Some(skan) = cached.skan.as_ref() {
                    part.prepared.skin_pose_into(
                        Some(skan),
                        Some(&part.skan_bone_map),
                        SkanPoseBlend::integer(cached.default_anim, 0, false),
                        &mut self.scratch_verts,
                        &mut self.scratch_bones,
                        &mut self.scratch_skan_world,
                        &mut self.scratch_qv,
                    );
                    for v in &self.scratch_verts {
                        expand(v.position);
                    }
                }
                let part_scale = part.prepared.part_scale();
                for b in part.prepared.bind_world() {
                    expand([
                        b[3][0] * part_scale,
                        b[3][2] * part_scale,
                        -b[3][1] * part_scale,
                    ]);
                }
                if !any {
                    LocalBounds {
                        center: [0.0; 3],
                        mesh_radius: 0.0,
                        origin_radius: 0.0,
                    }
                } else {
                    let center = [
                        (min_p[0] + max_p[0]) * 0.5,
                        (min_p[1] + max_p[1]) * 0.5,
                        (min_p[2] + max_p[2]) * 0.5,
                    ];
                    let hx = (max_p[0] - min_p[0]) * 0.5;
                    let hy = (max_p[1] - min_p[1]) * 0.5;
                    let hz = (max_p[2] - min_p[2]) * 0.5;
                    let mesh_radius = (hx * hx + hy * hy + hz * hz).sqrt();
                    let c_len =
                        (center[0] * center[0] + center[1] * center[1] + center[2] * center[2])
                            .sqrt();
                    LocalBounds {
                        center,
                        mesh_radius,
                        origin_radius: c_len + mesh_radius,
                    }
                }
            } else {
                LocalBounds {
                    center: [0.0; 3],
                    mesh_radius: 0.0,
                    origin_radius: 0.0,
                }
            }
        };
        self.skmd_part_bounds[skmd_idx][part_idx] = Some(bounds);
        bounds
    }

    pub(super) fn resolve_loli_light(
        &mut self,
        archive: &TagArchive,
        tag_id: FourCC,
    ) -> Option<(M3LocalLightParams, bool)> {
        if let Some(&cached) = self.loli_cache.get(&tag_id) {
            return cached;
        }
        let resolved = tag_data(archive, b"loli", tag_id)
            .and_then(|raw| LoliTag::from_bytes(&raw).ok())
            .or_else(|| {
                let chain = walk_lpgr_chain(archive, tag_id);
                let first = chain.lights.first()?.loli_tag;
                let raw = tag_data(archive, b"loli", first)?;
                LoliTag::from_bytes(&raw).ok()
            })
            .map(|loli| (M3LocalLightParams::from_loli(&loli), loli_flickers(&loli)));
        self.loli_cache.insert(tag_id, resolved);
        resolved
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure_cached_pose(
        &mut self,
        device: &wgpu::Device,
        skmd_idx: usize,
        part_idx: usize,
        anim_index: Option<usize>,
        frame: f32,
        clamp: bool,
        frame_id: u64,
    ) -> SkmdPoseKey {
        let (key, hit) = self.skmd_cache[skmd_idx].ensure_pose_quantized(
            device,
            &self.m3_model_renderer,
            part_idx,
            anim_index,
            frame,
            clamp,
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
        key
    }

    pub(super) fn push_ragdoll_verts(&mut self) -> PoseBufferRef {
        let byte_offset = self
            .dynamic_vertex_buffer
            .push_vertices(&self.scratch_verts);
        self.next_arena_version = self.next_arena_version.wrapping_add(1);
        self.scratch_arena_manifest
            .push(DynamicArenaEntryId::Ragdoll {
                version: self.next_arena_version,
            });
        PoseBufferRef::DynamicArena(byte_offset)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn skin_or_cache_pose(
        &mut self,
        device: &wgpu::Device,
        skmd_idx: usize,
        part_idx: usize,
        pose: SkanPoseBlend,
        frame_id: u64,
    ) -> PoseBufferRef {
        if self.skmd_cache[skmd_idx].skan.is_none() {
            let key =
                self.ensure_cached_pose(device, skmd_idx, part_idx, None, 0.0, false, frame_id);
            return PoseBufferRef::Cached(key);
        }
        let q_blend =
            (pose.blend_weight.clamp(0.0, 1.0) * f32::from(POSE_BLEND_STEPS)).round() as u8;
        let valid_prev = if q_blend > 0 {
            pose.prev_anim.and_then(|(pa_idx, pf_idx)| {
                let skan = self.skmd_cache[skmd_idx].skan.as_ref()?;
                let count = skan_animation_frame_count(skan, pa_idx);
                (count > 0).then_some((pa_idx, pf_idx.min(count - 1)))
            })
        } else {
            None
        };
        let Some((pa_idx, pf_idx)) = valid_prev else {
            let key = self.ensure_cached_pose(
                device,
                skmd_idx,
                part_idx,
                Some(pose.anim_index),
                pose.frame,
                pose.clamp,
                frame_id,
            );
            return PoseBufferRef::Cached(key);
        };
        if q_blend >= POSE_BLEND_STEPS {
            let key = self.ensure_cached_pose(
                device,
                skmd_idx,
                part_idx,
                Some(pa_idx),
                pf_idx as f32,
                true,
                frame_id,
            );
            return PoseBufferRef::Cached(key);
        }

        let count = self.skmd_cache[skmd_idx]
            .skan
            .as_ref()
            .map_or(0, |s| skan_animation_frame_count(s, pose.anim_index));
        let q_frame = quantize_pose_frame(pose.frame, count, pose.clamp);
        let bkey = BlendedPoseKey {
            skmd_idx,
            part_idx,
            anim_index: pose.anim_index,
            q_frame,
            prev_anim: pa_idx,
            prev_frame: pf_idx,
            q_blend,
        };
        if let Some(&byte_offset) = self.frame_blended_slices.get(&bkey) {
            self.pose_cache_hits = self.pose_cache_hits.wrapping_add(1);
            if let Some(cached) = self.blended_pose_cache.get(&bkey) {
                self.scratch_bones.clear();
                self.scratch_bones.extend_from_slice(&cached.bones);
            }
            return PoseBufferRef::DynamicArena(byte_offset);
        }
        if let Some(entry) = self.blended_pose_cache.get_mut(&bkey) {
            self.pose_cache_hits = self.pose_cache_hits.wrapping_add(1);
            entry.last_used_frame = frame_id;
            let byte_offset = self.dynamic_vertex_buffer.push_vertices(&entry.verts);
            self.scratch_arena_manifest
                .push(DynamicArenaEntryId::BlendedPose {
                    key: bkey,
                    version: entry.version,
                });
            self.scratch_bones.clear();
            self.scratch_bones.extend_from_slice(&entry.bones);
            self.frame_blended_slices.insert(bkey, byte_offset);
            return PoseBufferRef::DynamicArena(byte_offset);
        }

        let Some(part) = self.skmd_cache[skmd_idx].parts.get(part_idx) else {
            return PoseBufferRef::Cached(SkmdPoseKey {
                part_idx,
                anim_index: None,
                q_frame: 0,
            });
        };
        self.pose_cache_misses = self.pose_cache_misses.wrapping_add(1);
        let quantized_pose = SkanPoseBlend {
            anim_index: pose.anim_index,
            frame: q_frame as f32 / POSE_SUBFRAME_STEPS as f32,
            clamp: false,
            prev_anim: Some((pa_idx, pf_idx)),
            blend_weight: f32::from(q_blend) / f32::from(POSE_BLEND_STEPS),
        };
        part.prepared.skin_pose_into(
            self.skmd_cache[skmd_idx].skan.as_ref(),
            Some(&part.skan_bone_map),
            quantized_pose,
            &mut self.scratch_verts,
            &mut self.scratch_bones,
            &mut self.scratch_skan_world,
            &mut self.scratch_qv,
        );
        if self.blended_pose_cache.len() >= MAX_BLENDED_POSE_CACHE {
            self.blended_pose_cache.retain(|_, v| {
                frame_id.saturating_sub(v.last_used_frame) <= BLENDED_POSE_STALE_FRAMES
            });
            if self.blended_pose_cache.len() >= MAX_BLENDED_POSE_CACHE
                && let Some(lru_key) = self
                    .blended_pose_cache
                    .iter()
                    .filter(|(_, v)| v.last_used_frame < frame_id)
                    .min_by_key(|(_, v)| v.last_used_frame)
                    .map(|(&k, _)| k)
            {
                self.blended_pose_cache.remove(&lru_key);
            }
        }
        self.next_arena_version = self.next_arena_version.wrapping_add(1);
        let version = self.next_arena_version;
        let byte_offset = self
            .dynamic_vertex_buffer
            .push_vertices(&self.scratch_verts);
        self.scratch_arena_manifest
            .push(DynamicArenaEntryId::BlendedPose { key: bkey, version });
        self.blended_pose_cache.insert(
            bkey,
            CachedBlendedPose {
                verts: self.scratch_verts.clone(),
                bones: self.scratch_bones.clone(),
                last_used_frame: frame_id,
                version,
            },
        );
        self.frame_blended_slices.insert(bkey, byte_offset);
        PoseBufferRef::DynamicArena(byte_offset)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn collect_part_lpgrs(
        &self,
        owner: DynamicEffectOwner,
        slot_base: usize,
        skmd_idx: usize,
        part_idx: usize,
        pose_ref: PoseBufferRef,
        world_matrix: [[f32; 4]; 4],
        seed: usize,
        owner_color: Option<[u8; 3]>,
        out: &mut Vec<DynamicBoneEffect>,
    ) {
        let Some(cached) = self.skmd_cache.get(skmd_idx) else {
            return;
        };
        let Some(part) = cached.parts.get(part_idx) else {
            return;
        };
        if part.lpgr_attachments.is_empty() {
            return;
        }
        let part_scale = part.prepared.part_scale();
        match pose_ref {
            PoseBufferRef::Cached(pose_key) => {
                let Some(lpgr_mats) = cached.pose_cache.get(&pose_key).map(|p| &p.lpgr_bones)
                else {
                    return;
                };
                for (att_i, (&(_, lpgr_tag), &bone_zup)) in part
                    .lpgr_attachments
                    .iter()
                    .zip(lpgr_mats.iter())
                    .enumerate()
                {
                    let bone_yup = m3_bone_matrix_yup(bone_zup, part_scale, 1.0);
                    let bone_world = m3_mat4_mul(world_matrix, bone_yup);
                    let pos = [bone_world[3][0], bone_world[3][1], bone_world[3][2]];
                    let phase = (seed as f32) * 1.73 + (att_i as f32) * 0.61;
                    out.push(DynamicBoneEffect {
                        owner,
                        slot: slot_base + att_i,
                        pos,
                        tag: lpgr_tag,
                        phase,
                        owner_color,
                    });
                }
            }
            PoseBufferRef::DynamicArena(_) => {
                for (att_i, &(bi, lpgr_tag)) in part.lpgr_attachments.iter().enumerate() {
                    let Some(&bone_zup) = self.scratch_bones.get(bi) else {
                        continue;
                    };
                    let bone_yup = m3_bone_matrix_yup(bone_zup, part_scale, 1.0);
                    let bone_world = m3_mat4_mul(world_matrix, bone_yup);
                    let pos = [bone_world[3][0], bone_world[3][1], bone_world[3][2]];
                    let phase = (seed as f32) * 1.73 + (att_i as f32) * 0.61;
                    out.push(DynamicBoneEffect {
                        owner,
                        slot: slot_base + att_i,
                        pos,
                        tag: lpgr_tag,
                        phase,
                        owner_color,
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_attached_skmds(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        archive: &TagArchive,
        owner: DynamicEffectOwner,
        parent_skmd_idx: usize,
        parent_part_idx: usize,
        parent_pose_ref: PoseBufferRef,
        parent_world: [[f32; 4]; 4],
        parent_lpgr_world: [[f32; 4]; 4],
        primary_color: Option<[u8; 3]>,
        secondary_color: Option<[u8; 3]>,
        attached_parts: &[u16],
        runtime_attached: Option<&[mandrake_m3_sim::M3AttachedSkmdSnapshot]>,
        seed: usize,
        sim_tick: u32,
        depth: usize,
        mut main_target: Option<&mut Vec<VisibleModelEntry>>,
        mut shadow_target: Option<&mut Vec<VisibleModelEntry>>,
        dynamic_lpgrs: &mut Vec<DynamicBoneEffect>,
    ) {
        if depth >= 4 {
            return;
        }
        let Some(parent_cached) = self.skmd_cache.get(parent_skmd_idx) else {
            return;
        };
        let Some(parent_part) = parent_cached.parts.get(parent_part_idx) else {
            return;
        };
        let parent_scale = parent_part.prepared.part_scale();
        let pending: Vec<(FourCC, i16, [[f32; 4]; 4])> = if let Some(runtime) = runtime_attached {
            if runtime.is_empty() {
                return;
            }
            match parent_pose_ref {
                PoseBufferRef::Cached(parent_pose_key) => {
                    let Some(all_mats) = parent_cached
                        .pose_cache
                        .get(&parent_pose_key)
                        .map(|p| &p.all_bones)
                    else {
                        return;
                    };
                    runtime
                        .iter()
                        .filter_map(|att| {
                            let m = all_mats.get(usize::from(att.bone_slot)).copied()?;
                            Some((att.skmd_tag, att.skmd_part as i16, m))
                        })
                        .collect()
                }
                PoseBufferRef::DynamicArena(_) => runtime
                    .iter()
                    .filter_map(|att| {
                        let m = self
                            .scratch_bones
                            .get(usize::from(att.bone_slot))
                            .copied()?;
                        Some((att.skmd_tag, att.skmd_part as i16, m))
                    })
                    .collect(),
            }
        } else {
            if parent_part.skmd_attachments.is_empty() {
                return;
            }
            match parent_pose_ref {
                PoseBufferRef::Cached(parent_pose_key) => {
                    let Some(attach_mats) = parent_cached
                        .pose_cache
                        .get(&parent_pose_key)
                        .map(|p| &p.attach_bones)
                    else {
                        return;
                    };
                    parent_part
                        .skmd_attachments
                        .iter()
                        .zip(attach_mats.iter())
                        .enumerate()
                        .map(|(att_i, (&(_, child_id), &bone_zup))| {
                            let req_part = attached_parts.get(att_i).map_or(-1, |&p| p as i16);
                            (child_id, req_part, bone_zup)
                        })
                        .collect()
                }
                PoseBufferRef::DynamicArena(_) => parent_part
                    .skmd_attachments
                    .iter()
                    .enumerate()
                    .filter_map(|(att_i, &(bi, child_id))| {
                        let req_part = attached_parts.get(att_i).map_or(-1, |&p| p as i16);
                        self.scratch_bones
                            .get(bi)
                            .copied()
                            .map(|m| (child_id, req_part, m))
                    })
                    .collect(),
            }
        };

        for (att_i, (child_id, child_req_part, bone_zup)) in pending.into_iter().enumerate() {
            let Some(child_skmd_idx) = self.ensure_skmd(
                archive,
                child_id,
                "idle",
                primary_color,
                secondary_color,
                device,
                queue,
            ) else {
                continue;
            };
            let child_seed = seed.wrapping_mul(31).wrapping_add(att_i);
            let (child_part_idx, child_scale, child_default_anim, child_frame, child_alpha_tested) = {
                let child_cached = &self.skmd_cache[child_skmd_idx];
                let child_part_idx = child_cached.pick_part_index(child_req_part, child_seed);
                let child_scale = child_cached
                    .parts
                    .get(child_part_idx)
                    .map_or(1.0, |p| p.prepared.part_scale());
                let child_frame = if child_cached.default_frame_count > 1 {
                    sim_tick as usize
                } else {
                    0
                };
                let child_alpha_tested = child_cached
                    .parts
                    .get(child_part_idx)
                    .map(|p| p.gpu.alpha_tested);
                (
                    child_part_idx,
                    child_scale,
                    child_cached.default_anim,
                    child_frame,
                    child_alpha_tested,
                )
            };
            let child_pose_ref = PoseBufferRef::Cached(self.ensure_cached_pose(
                device,
                child_skmd_idx,
                child_part_idx,
                Some(child_default_anim),
                child_frame as f32,
                false,
                self.render_frame_id,
            ));

            let (child_world, child_lpgr_world) = attached_child_world_matrices(
                parent_world,
                parent_lpgr_world,
                bone_zup,
                parent_scale,
                child_scale,
            );
            if let Some(alpha_tested) = child_alpha_tested {
                let entry = VisibleModelEntry {
                    skmd_idx: child_skmd_idx,
                    part_idx: child_part_idx,
                    pose_ref: child_pose_ref,
                    alpha_tested,
                    uniforms: M3ModelUniforms::from_matrix(child_world),
                };
                if let Some(target) = main_target.as_deref_mut() {
                    target.push(entry);
                }
                if let Some(target) = shadow_target.as_deref_mut() {
                    target.push(entry);
                }
            }

            let child_slot_base = (depth + 1) * 64 + att_i * 8;
            self.collect_part_lpgrs(
                owner,
                child_slot_base,
                child_skmd_idx,
                child_part_idx,
                child_pose_ref,
                child_lpgr_world,
                child_seed,
                primary_color,
                dynamic_lpgrs,
            );

            self.emit_attached_skmds(
                device,
                queue,
                archive,
                owner,
                child_skmd_idx,
                child_part_idx,
                child_pose_ref,
                child_world,
                child_lpgr_world,
                primary_color,
                secondary_color,
                &[],
                None,
                child_seed,
                sim_tick,
                depth + 1,
                main_target.as_deref_mut(),
                shadow_target.as_deref_mut(),
                dynamic_lpgrs,
            );
        }
    }

    pub(super) fn paint_stains(
        &mut self,
        queue: &wgpu::Queue,
        map: &M3Map,
        blood_marks: &[mandrake_m3_sim::M3BloodMark],
        ground_stains: &[mandrake_m3_sim::M3GroundStain],
    ) {
        if blood_marks.is_empty() && ground_stains.is_empty() {
            return;
        }
        let (Some(surface), Some(tex)) =
            (self.terrain_stains.as_mut(), self.landscape_tex.as_ref())
        else {
            return;
        };
        self.scratch_stain_dirty.clear();
        for mark in blood_marks {
            if let Some(rect) = surface.apply_blood_mark(
                &map.mesh.mesh,
                mark.x,
                mark.y,
                mark.r,
                mark.g,
                mark.b,
                mark.intensity,
            ) {
                self.scratch_stain_dirty.push(rect);
            }
        }
        for stain in ground_stains {
            let stacks = self
                .stain_txst_cache
                .entry(stain.txst_tag)
                .or_insert_with(|| {
                    tag_data(&map.archive, b"txst", stain.txst_tag)
                        .and_then(|d| TxstTag::from_bytes(&d).ok())
                        .map(|txst| {
                            txst.stacks
                                .iter()
                                .filter_map(|s| {
                                    let t = s.textures.first()?;
                                    let rgba = t.decode_rgba().ok()?;
                                    Some((u32::from(t.width), u32::from(t.height), rgba))
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                });
            if stacks.is_empty() {
                continue;
            }
            let hash = (stain.tick as usize).wrapping_mul(2_654_435_761)
                ^ (stain.x as usize).wrapping_mul(224_682_251)
                ^ (stain.y as usize).wrapping_mul(3_266_489_917);
            let (sw, sh, ref srgba) = stacks[hash % stacks.len()];
            let orientation = ((hash >> 8) & 0x7) as u8;
            if let Some(rect) = surface.apply_texture_stain(
                &map.mesh.mesh,
                stain.x,
                stain.y,
                sw,
                sh,
                srgba,
                orientation,
            ) {
                self.scratch_stain_dirty.push(rect);
            }
        }
        self.stain_coalescer.upload_dirty_rects(
            surface,
            &self.scratch_stain_dirty,
            |rect, rgba| {
                tex.write_region(queue, rect, rgba);
            },
        );
    }

    pub(super) fn update_footprints(
        &mut self,
        queue: &wgpu::Queue,
        map: &M3Map,
        snap: &M3SimSnapshot,
    ) {
        let adv = self
            .footprint_tracker
            .advance(&map.archive, snap, &mut self.scratch_footprints);
        if !adv.stepped && !adv.rewound {
            return;
        }
        let snow_weather = self
            .weather_rain
            .as_ref()
            .is_some_and(M3WeatherRain::is_snow);
        let (Some(surface), Some(tex)) =
            (self.terrain_stains.as_mut(), self.landscape_tex.as_ref())
        else {
            return;
        };
        self.scratch_stain_dirty.clear();
        if adv.rewound {
            surface.clear_footprints(&mut self.scratch_stain_dirty);
        }
        for fp in &self.scratch_footprints {
            surface.apply_footprint(
                &map.mesh.mesh,
                fp.fixed_x,
                fp.fixed_y,
                fp.intensity,
                snap.tick,
                snow_weather,
                &mut self.scratch_stain_dirty,
            );
        }
        surface.fade_footprints(snap.tick, &mut self.scratch_stain_dirty);
        self.stain_coalescer.upload_dirty_rects(
            surface,
            &self.scratch_stain_dirty,
            |rect, rgba| {
                tex.write_region(queue, rect, rgba);
            },
        );
    }

    fn collect_base_lights(
        &mut self,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        cam_target: [f32; 3],
        t_sec: f32,
        candidate_lights: &mut Vec<(f32, PointLight)>,
    ) {
        if let Some(snap) = snapshot {
            for (idx, ll) in snap.local_lights.iter().enumerate() {
                if let Some((lp, flickers)) = self.resolve_loli_light(&map.archive, ll.tag) {
                    let pos = m3_fixed_to_world(&map.mesh.mesh, ll.x, ll.y, ll.z);
                    let mut intensity = lp.intensity;
                    if flickers {
                        intensity *= flicker_multiplier(t_sec, idx as f32 * 1.37);
                    }
                    let pl = PointLight {
                        pos: [pos[0], pos[1] + 0.6, pos[2], lp.radius_cells],
                        color: [lp.color[0], lp.color[1], lp.color[2], intensity],
                    };
                    candidate_lights.push((light_sort_key(&pl, cam_target), pl));
                }
            }
        } else {
            for l in &self.local_lights {
                let mut pl = l.base;
                if l.flickers {
                    pl.color[3] *= flicker_multiplier(t_sec, l.phase);
                }
                candidate_lights.push((light_sort_key(&pl, cam_target), pl));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_visible_models(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        prev_snapshot: Option<&M3SimSnapshot>,
        alpha: f32,
        cam_eye: [f32; 3],
        cam_target: [f32; 3],
        cull_radius_sq: f32,
        camera_frustum: &Frustum,
        shadow_frustum: &Frustum,
        sim_tick: u32,
        frame_id: u64,
        rewound: bool,
        mut ragdolls: Option<&mut M3RagdollManager>,
        visible_scenery: &mut Vec<VisibleModelEntry>,
        shadow_static: &mut Vec<VisibleModelEntry>,
        visible_dynamic: &mut Vec<VisibleModelEntry>,
        shadow_dynamic: &mut Vec<VisibleModelEntry>,
        visible_translucent: &mut Vec<VisibleModelEntry>,
        dynamic_lpgrs: &mut Vec<DynamicBoneEffect>,
        pending_visual_lpgrs: &mut Vec<PendingVisualLpgr>,
    ) {
        self.dynamic_vertex_buffer.clear();
        self.frame_blended_slices.clear();
        self.scratch_arena_manifest.clear();
        if rewound {
            self.blended_pose_cache.clear();
            self.uploaded_arena_manifest.clear();
        }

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
            self.emit_attached_skmds(
                device,
                queue,
                &map.archive,
                DynamicEffectOwner::Placed(seed),
                skmd_idx,
                part_idx,
                PoseBufferRef::Cached(pose_key),
                matrix,
                matrix,
                pcol,
                scol,
                &[],
                None,
                seed,
                sim_tick,
                0,
                in_camera.then_some(&mut *visible_scenery),
                in_shadow.then_some(&mut *shadow_static),
                dynamic_lpgrs,
            );
        }
        self.scratch_static_attachments = static_attachments;

        if rewound {
            self.prev_proj_lookup_key = None;
            self.proj_transform_cache.clear();
        }

        if let Some(snap) = snapshot {
            let interp_prev = if alpha < 0.9999 { prev_snapshot } else { None };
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

            if self.scenery_transform_cache.len() < snap.scenery.len() {
                self.scenery_transform_cache
                    .resize(snap.scenery.len(), None);
            }
            for (scenery_idx, s) in snap.scenery.iter().enumerate() {
                if !s.alive {
                    self.tree_sway.remove(&s.object_index);
                    continue;
                }
                let Some(skmd_id) = s.skmd_tag else {
                    continue;
                };
                if new_sway_tick
                    && s.sway
                    && !self.scratch_sway_waves.is_empty()
                    && let Some(entry) = self.tree_sway.get_mut(&s.object_index)
                {
                    for wave in &self.scratch_sway_waves {
                        if let Some(speed) =
                            wave.knockback_for_tree(s.x, s.y, s.z, s.col_radius, s.min_z, s.max_z)
                        {
                            entry.instance.apply_explosion_impulse(
                                [s.x, s.y, s.z],
                                s.min_z,
                                s.max_z,
                                wave.origin,
                                speed,
                            );
                        }
                    }
                }
                let animated_or_attached = s.anim_index.is_some() || !s.attached_skmds.is_empty();
                let cached_xform = self.scenery_transform_cache[scenery_idx].filter(|c| {
                    c.object_index == s.object_index
                        && c.x == s.x
                        && c.y == s.y
                        && c.z == s.z
                        && c.facing == s.facing
                        && c.pitch == s.pitch
                        && c.roll == s.roll
                        && c.scale == s.scale
                        && c.skmd_tag == skmd_id
                        && c.skmd_part == s.skmd_part as i16
                        && c.sway == s.sway
                        && c.animated_or_attached == animated_or_attached
                });
                let (
                    skmd_idx,
                    part_idx,
                    alpha_tested,
                    has_lpgr_attachments,
                    model_u,
                    in_camera,
                    in_shadow,
                ) = if let Some(c) = cached_xform {
                    let dx = c.world_pos[0] - cam_target[0];
                    let dz = c.world_pos[2] - cam_target[2];
                    if dx * dx + dz * dz > cull_radius_sq {
                        continue;
                    }
                    let in_camera =
                        camera_frustum.intersects_sphere(c.bound_center, c.bound_radius);
                    let in_shadow =
                        shadow_frustum.intersects_sphere(c.bound_center, c.bound_radius);
                    if !in_camera && !in_shadow && !c.has_lpgr_attachments {
                        continue;
                    }
                    (
                        c.skmd_idx,
                        c.part_idx,
                        c.alpha_tested,
                        c.has_lpgr_attachments,
                        c.uniforms,
                        in_camera,
                        in_shadow,
                    )
                } else {
                    let world_pos = m3_fixed_to_world(&map.mesh.mesh, s.x, s.y, s.z);
                    let dx = world_pos[0] - cam_target[0];
                    let dz = world_pos[2] - cam_target[2];
                    if dx * dx + dz * dz > cull_radius_sq {
                        continue;
                    }
                    let Some(skmd_idx) =
                        self.ensure_skmd(&map.archive, skmd_id, "", None, None, device, queue)
                    else {
                        continue;
                    };
                    if self.skmd_cache[skmd_idx].parts.is_empty() {
                        self.scenery_transform_cache[scenery_idx] = None;
                        if !self.skmd_cache[skmd_idx].attachments.is_empty() {
                            let scale = if s.scale > 0 {
                                f32::from(s.scale) / 256.0
                            } else {
                                1.0
                            };
                            let matrix =
                                m3_model_matrix_angles(world_pos, s.facing, s.pitch, s.roll, scale);
                            for (att_i, att) in
                                self.skmd_cache[skmd_idx].attachments.iter().enumerate()
                            {
                                let pos = transform_point(&matrix, att.local_pos);
                                let phase = (s.object_index as f32) * 1.73 + (att_i as f32) * 0.61;
                                dynamic_lpgrs.push(DynamicBoneEffect {
                                    owner: DynamicEffectOwner::Scenery(s.object_index),
                                    slot: att_i,
                                    pos,
                                    tag: att.tag,
                                    phase,
                                    owner_color: None,
                                });
                            }
                        }
                        continue;
                    }
                    let part_idx = self.skmd_cache[skmd_idx]
                        .pick_part_index(s.skmd_part as i16, s.object_index);
                    let Some((alpha_tested, has_static_att, has_lpgr_attachments)) =
                        self.skmd_cache[skmd_idx].parts.get(part_idx).map(|p| {
                            (
                                p.gpu.alpha_tested,
                                !p.skmd_attachments.is_empty(),
                                !p.lpgr_attachments.is_empty(),
                            )
                        })
                    else {
                        continue;
                    };
                    let scale = if s.scale > 0 {
                        f32::from(s.scale) / 256.0
                    } else {
                        1.0
                    };
                    let matrix =
                        m3_model_matrix_angles(world_pos, s.facing, s.pitch, s.roll, scale);
                    let model_u = M3ModelUniforms::from_matrix(matrix);
                    let bounds = self.ensure_part_bounds(skmd_idx, part_idx);
                    let bound_center = transform_point_mat4(&matrix, bounds.center);
                    let bound_radius = if s.sway || s.anim_index.is_some() {
                        bounds.mesh_radius * scale * 1.40 + 1.0
                    } else if has_static_att || !s.attached_skmds.is_empty() {
                        bounds.mesh_radius * scale * 1.25 + 1.5
                    } else {
                        bounds.mesh_radius * scale * 1.05 + 0.5
                    };
                    self.scenery_transform_cache[scenery_idx] = Some(CachedSceneryTransform {
                        object_index: s.object_index,
                        x: s.x,
                        y: s.y,
                        z: s.z,
                        facing: s.facing,
                        pitch: s.pitch,
                        roll: s.roll,
                        scale: s.scale,
                        skmd_tag: skmd_id,
                        skmd_part: s.skmd_part as i16,
                        sway: s.sway,
                        animated_or_attached,
                        skmd_idx,
                        part_idx,
                        alpha_tested,
                        has_lpgr_attachments,
                        world_pos,
                        bound_center,
                        bound_radius,
                        uniforms: model_u,
                    });
                    let in_camera = camera_frustum.intersects_sphere(bound_center, bound_radius);
                    let in_shadow = shadow_frustum.intersects_sphere(bound_center, bound_radius);
                    if !in_camera && !in_shadow && !has_lpgr_attachments {
                        continue;
                    }
                    (
                        skmd_idx,
                        part_idx,
                        alpha_tested,
                        has_lpgr_attachments,
                        model_u,
                        in_camera,
                        in_shadow,
                    )
                };
                let matrix = model_u.model_matrix;
                if !in_camera && !in_shadow {
                    if has_lpgr_attachments {
                        let pose_ref = PoseBufferRef::Cached(self.ensure_cached_pose(
                            device,
                            skmd_idx,
                            part_idx,
                            s.anim_index.map(usize::from),
                            f32::from(s.frame_index) + s.frame_frac,
                            s.anim_clamped,
                            frame_id,
                        ));
                        self.collect_part_lpgrs(
                            DynamicEffectOwner::Scenery(s.object_index),
                            0,
                            skmd_idx,
                            part_idx,
                            pose_ref,
                            matrix,
                            s.object_index,
                            None,
                            dynamic_lpgrs,
                        );
                    }
                    continue;
                }
                let pose_ref = if s.sway
                    && self.skmd_cache[skmd_idx]
                        .parts
                        .get(part_idx)
                        .and_then(|p| p.sway_mesh.as_ref())
                        .is_some()
                {
                    let part = &self.skmd_cache[skmd_idx].parts[part_idx];
                    let sway_mesh = part.sway_mesh.as_ref().unwrap();
                    let need_attachments = !s.attached_skmds.is_empty()
                        || !part.skmd_attachments.is_empty()
                        || !part.lpgr_attachments.is_empty();
                    let was_new = self.tree_sway.get(&s.object_index).is_none_or(|e| {
                        e.skmd_idx != skmd_idx
                            || e.part_idx != part_idx
                            || e.x != s.x
                            || e.y != s.y
                            || e.z != s.z
                            || e.facing != s.facing
                    });
                    if was_new {
                        self.tree_sway.insert(
                            s.object_index,
                            CachedTreeSway {
                                skmd_idx,
                                part_idx,
                                x: s.x,
                                y: s.y,
                                z: s.z,
                                facing: s.facing,
                                instance: TreeSwayInstance::new(sway_mesh, s.x, s.y, s.z, s.facing),
                                cached_verts: Vec::new(),
                                cached_bones: Vec::new(),
                                cached_tick: None,
                                cached_q_alpha: u8::MAX,
                                version: 0,
                            },
                        );
                    }
                    let entry = self.tree_sway.get_mut(&s.object_index).unwrap();
                    if was_new && new_sway_tick && !self.scratch_sway_waves.is_empty() {
                        for wave in &self.scratch_sway_waves {
                            if let Some(speed) = wave.knockback_for_tree(
                                s.x,
                                s.y,
                                s.z,
                                s.col_radius,
                                s.min_z,
                                s.max_z,
                            ) {
                                entry.instance.apply_explosion_impulse(
                                    [s.x, s.y, s.z],
                                    s.min_z,
                                    s.max_z,
                                    wave.origin,
                                    speed,
                                );
                            }
                        }
                    }
                    if entry.instance.last_stepped_tick() != Some(snap.tick) {
                        entry
                            .instance
                            .step(sway_mesh, snap.tick, snap.wind_velocity);
                    }
                    let q_alpha_4 = if entry.instance.has_blast() {
                        (alpha * 4.0).round() as u8
                    } else if entry.instance.max_bone_delta() > TREE_SWAY_BONE_EPS {
                        ((alpha * 2.0).round() as u8) * 2
                    } else {
                        4
                    };
                    if entry.cached_tick == Some(snap.tick)
                        && entry.cached_q_alpha == q_alpha_4
                        && !entry.cached_verts.is_empty()
                    {
                        self.tree_sway_cache_hits = self.tree_sway_cache_hits.wrapping_add(1);
                        if need_attachments {
                            self.scratch_bones.clear();
                            self.scratch_bones.extend_from_slice(&entry.cached_bones);
                        }
                    } else {
                        entry.instance.interpolated_bones(
                            f32::from(q_alpha_4) * 0.25,
                            &mut self.scratch_bones,
                        );
                        let unchanged = !entry.cached_verts.is_empty()
                            && bones_within_eps(
                                &entry.cached_bones,
                                &self.scratch_bones,
                                TREE_SWAY_BONE_EPS,
                            );
                        if unchanged {
                            self.tree_sway_cache_hits = self.tree_sway_cache_hits.wrapping_add(1);
                        } else {
                            self.tree_sway_cache_misses =
                                self.tree_sway_cache_misses.wrapping_add(1);
                            sway_mesh.skin_with_bones(
                                &self.scratch_bones,
                                &mut entry.cached_verts,
                                &mut self.scratch_qv,
                            );
                            entry.cached_bones.clear();
                            entry.cached_bones.extend_from_slice(&self.scratch_bones);
                            self.next_arena_version = self.next_arena_version.wrapping_add(1);
                            entry.version = self.next_arena_version;
                        }
                        entry.cached_tick = Some(snap.tick);
                        entry.cached_q_alpha = q_alpha_4;
                    }
                    let byte_offset = self
                        .dynamic_vertex_buffer
                        .push_vertices(&entry.cached_verts);
                    self.scratch_arena_manifest
                        .push(DynamicArenaEntryId::SwayTree {
                            object_index: s.object_index,
                            version: entry.version,
                        });
                    PoseBufferRef::DynamicArena(byte_offset)
                } else if let Some(cur_anim) = s.anim_index {
                    let prev_s = interp_prev.and_then(|ps| {
                        ps.scenery
                            .get(scenery_idx)
                            .filter(|prev| prev.object_index == s.object_index)
                            .or_else(|| {
                                ps.scenery
                                    .binary_search_by_key(&s.object_index, |prev| prev.object_index)
                                    .ok()
                                    .map(|i| &ps.scenery[i])
                            })
                    });
                    let frame_count = self.skmd_cache[skmd_idx].skan.as_ref().map_or(1, |sk| {
                        skan_animation_frame_count(sk, usize::from(cur_anim))
                    });
                    let pose = interpolate_skan_pose(
                        prev_s.and_then(|ps| ps.anim_index),
                        prev_s.map_or(s.frame_index, |ps| ps.frame_index),
                        prev_s.map_or(s.frame_frac, |ps| ps.frame_frac),
                        prev_s.and_then(|ps| ps.prev_anim),
                        prev_s.map_or(s.blend_weight, |ps| ps.blend_weight),
                        cur_anim,
                        s.frame_index,
                        s.frame_frac,
                        s.prev_anim,
                        s.prev_frame,
                        s.blend_weight,
                        s.anim_clamped,
                        frame_count,
                        alpha,
                    );
                    self.skin_or_cache_pose(device, skmd_idx, part_idx, pose, frame_id)
                } else {
                    // Original engine renders bind pose when a skeletal model has no active or held animation.
                    PoseBufferRef::Cached(
                        self.ensure_cached_pose(
                            device, skmd_idx, part_idx, None, 0.0, false, frame_id,
                        ),
                    )
                };
                let entry = VisibleModelEntry {
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    alpha_tested,
                    uniforms: model_u,
                };
                let is_dynamic_scenery = s.sway || (s.animating && s.anim_index.is_some());
                let (att_main, att_shadow) = if is_dynamic_scenery {
                    if in_camera {
                        visible_dynamic.push(entry);
                    }
                    if in_shadow {
                        shadow_dynamic.push(entry);
                    }
                    (
                        in_camera.then_some(&mut *visible_dynamic),
                        in_shadow.then_some(&mut *shadow_dynamic),
                    )
                } else {
                    if in_camera {
                        visible_scenery.push(entry);
                    }
                    if in_shadow {
                        shadow_static.push(entry);
                    }
                    (
                        in_camera.then_some(&mut *visible_scenery),
                        in_shadow.then_some(&mut *shadow_static),
                    )
                };

                if has_lpgr_attachments {
                    self.collect_part_lpgrs(
                        DynamicEffectOwner::Scenery(s.object_index),
                        0,
                        skmd_idx,
                        part_idx,
                        pose_ref,
                        matrix,
                        s.object_index,
                        None,
                        dynamic_lpgrs,
                    );
                }

                self.emit_attached_skmds(
                    device,
                    queue,
                    &map.archive,
                    DynamicEffectOwner::Scenery(s.object_index),
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    matrix,
                    matrix,
                    None,
                    None,
                    &s.attached_skmd_parts,
                    Some(&s.attached_skmds),
                    s.object_index,
                    sim_tick,
                    0,
                    att_main,
                    att_shadow,
                    dynamic_lpgrs,
                );
            }

            for m in &snap.monsters {
                if !m.active || monster_is_hidden_submerged_enemy(m) {
                    continue;
                }
                let Some(skmd_id) = m.skmd_tag else {
                    continue;
                };
                let prev_m = interp_prev.and_then(|ps| {
                    ps.monsters.get(m.monster_index).filter(|pm| {
                        pm.monster_id == m.monster_id && pm.object_index == m.object_index
                    })
                });
                let (world_pos, yaw) =
                    interpolate_monster_transform(&map.mesh.mesh, prev_m, m, alpha);
                let dx = world_pos[0] - cam_target[0];
                let dz = world_pos[2] - cam_target[2];
                if dx * dx + dz * dz > cull_radius_sq {
                    continue;
                }
                const COARSE_MONSTER_RADIUS: f32 = 12.0;
                let coarse_in_cam =
                    camera_frustum.intersects_sphere(world_pos, COARSE_MONSTER_RADIUS);
                let coarse_in_shadow =
                    shadow_frustum.intersects_sphere(world_pos, COARSE_MONSTER_RADIUS);
                if !coarse_in_cam && !coarse_in_shadow {
                    continue;
                }
                let (pcol, scol) = self.unit_team_colors(&map.archive, m.unit_tag);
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
                let in_shadow = coarse_in_shadow
                    && shadow_frustum.intersects_sphere(bound_center, bound_radius);
                if !in_camera && !in_shadow {
                    continue;
                }
                let mut matrix = m3_model_matrix_ypr(world_pos, yaw, 0.0, 0.0, scale);
                let mut suppress_attachments = false;
                let mut ragdoll_hidden = false;
                let ragdoll_skinned = if let Some(rm) = ragdolls.as_deref_mut()
                    && let Some(part) = self.skmd_cache[skmd_idx].parts.get(part_idx)
                {
                    let skan = self.skmd_cache[skmd_idx].skan.as_ref();
                    let default_anim = self.skmd_cache[skmd_idx].default_anim;
                    let default_frame_count = self.skmd_cache[skmd_idx].default_frame_count;
                    let live_pose = if let Some(cur_anim) = m.anim_index {
                        let frame_count = skan
                            .map_or(1, |s| skan_animation_frame_count(s, usize::from(cur_anim)));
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
                            false,
                            frame_count,
                            alpha,
                        )
                    } else {
                        let frame_index = sim_tick as usize
                            + (m.monster_index.wrapping_mul(17) % default_frame_count.max(1));
                        SkanPoseBlend::integer(default_anim, frame_index, false)
                    };
                    let scratch_skan_world = &mut self.scratch_skan_world;
                    match rm.resolve_monster_bones(
                        m.monster_index,
                        m.skelmodel_id,
                        skmd_id,
                        part_idx,
                        &part.prepared,
                        |out_live| {
                            part.prepared.evaluate_bones_zup_blended_into(
                                skan,
                                Some(&part.skan_bone_map),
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
                    let frame_count = self.skmd_cache[skmd_idx]
                        .skan
                        .as_ref()
                        .map_or(1, |s| skan_animation_frame_count(s, usize::from(cur_anim)));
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
                        false,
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
                        pos: world_pos,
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
                        pcol,
                        scol,
                        &m.attached_skmd_parts,
                        Some(&m.attached_skmds),
                        effect_seed,
                        sim_tick,
                        0,
                        in_camera.then_some(&mut *visible_dynamic),
                        in_shadow.then_some(&mut *shadow_dynamic),
                        dynamic_lpgrs,
                    );
                }
            }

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
                                && c.skelmodel_id == p.skelmodel_id
                                && (snap.tick > c.stable_tick || alpha >= 0.9999)
                        })
                } else {
                    None
                };

                let (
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
                    xform,
                    prev_p,
                ) = if let Some(c) = cached_proj {
                    let dx = c.world_pos[0] - cam_target[0];
                    let dz = c.world_pos[2] - cam_target[2];
                    if dx * dx + dz * dz > cull_radius_sq {
                        continue;
                    }
                    let bound_radius = c.bound_radius + if ragdolls.is_some() { 1.5 } else { 0.0 };
                    let in_camera = camera_frustum.intersects_sphere(c.world_pos, bound_radius);
                    let in_shadow = c.casts_shadow
                        && shadow_frustum.intersects_sphere(c.world_pos, bound_radius);
                    if !in_camera && !in_shadow {
                        continue;
                    }
                    let effect_seed = if p.skelmodel_id != 0 {
                        p.skelmodel_id as usize
                    } else {
                        proj_idx
                    };
                    (
                        c.world_pos,
                        c.scale_f,
                        1.0f32,
                        0.0f32,
                        c.primary_color,
                        c.secondary_color,
                        c.skmd_idx,
                        c.part_idx,
                        effect_seed,
                        in_camera,
                        in_shadow,
                        Some(c.alpha_tested),
                        c.has_lpgr_attachments,
                        c.has_skmd_attachments,
                        c.uniforms.model_matrix,
                        super::skmd::ProjectileTransform {
                            pos: c.world_pos,
                            yaw: c.yaw,
                            pitch: c.pitch_rad,
                            roll: c.roll_rad,
                        },
                        Some(p),
                    )
                } else {
                    let prev_p = interp_prev.and_then(|ps| {
                        let &pi = self.prev_proj_lookup.get(&p.object_index)?;
                        ps.projectiles.get(pi).filter(|pp| {
                            pp.proj_tag == p.proj_tag && pp.object_generation == p.object_generation
                        })
                    });
                    let xform = interpolate_projectile_transform(&map.mesh.mesh, prev_p, p, alpha);
                    let mut world_pos = xform.pos;
                    let mut scale = if p.scale > 0 {
                        f32::from(p.scale) / 256.0
                    } else {
                        1.0
                    };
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
                    let coarse_in_cam =
                        camera_frustum.intersects_sphere(world_pos, COARSE_PROJ_RADIUS);
                    let coarse_in_shadow =
                        shadow_frustum.intersects_sphere(world_pos, COARSE_PROJ_RADIUS);
                    if !coarse_in_cam && !coarse_in_shadow {
                        continue;
                    }
                    let (pcol, scol) = p
                        .unit_tag
                        .map_or((None, None), |ut| self.unit_team_colors(&map.archive, ut));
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
                    let bound_radius =
                        base_bound_radius + if ragdolls.is_some() { 1.5 } else { 0.0 };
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
                        self.proj_transform_cache[p.object_index] =
                            Some(CachedProjectileTransform {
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
                    (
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
                        xform,
                        prev_p,
                    )
                };
                let _ = world_pos;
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
                                            ragdoll_matrix[3][axis] += (tain_world[axis]
                                                - ragdoll_matrix[3][axis])
                                                * fade_t;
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
                let ragdoll_pose_ref = ragdoll_skinned.then(|| self.push_ragdoll_verts());
                let mut model_u = M3ModelUniforms::from_matrix(matrix);
                model_u.tint[3] = fade_alpha;
                let pose_ref = if let Some(pose_ref) = ragdoll_pose_ref {
                    pose_ref
                } else if let Some(cur_anim) = p.anim_index {
                    let frame_count = self.skmd_cache[skmd_idx]
                        .skan
                        .as_ref()
                        .map_or(1, |s| skan_animation_frame_count(s, usize::from(cur_anim)));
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
                        p.anim_clamped,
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
                if let Some(alpha_tested) = alpha_tested_opt {
                    let entry = VisibleModelEntry {
                        skmd_idx,
                        part_idx,
                        pose_ref,
                        alpha_tested,
                        uniforms: model_u,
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
                if has_lpgr_attachments {
                    self.collect_part_lpgrs(
                        owner,
                        0,
                        skmd_idx,
                        part_idx,
                        pose_ref,
                        matrix,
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
                        pcol,
                        scol,
                        &p.attached_skmd_parts,
                        Some(&p.attached_skmds),
                        effect_seed,
                        sim_tick,
                        0,
                        in_camera.then_some(&mut *visible_dynamic),
                        in_shadow.then_some(&mut *shadow_dynamic),
                        dynamic_lpgrs,
                    );
                }
            }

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
                    let (pcol, scol) = vp
                        .unit_tag
                        .map_or((None, None), |ut| self.unit_team_colors(&map.archive, ut));
                    let Some(skmd_idx) = self.ensure_skmd(
                        &map.archive,
                        vp.skmd_id,
                        "idle",
                        pcol,
                        scol,
                        device,
                        queue,
                    ) else {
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
                    let in_camera = coarse_in_cam
                        && camera_frustum.intersects_sphere(bound_center, bound_radius);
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
                        let entry = VisibleModelEntry {
                            skmd_idx,
                            part_idx,
                            pose_ref,
                            alpha_tested,
                            uniforms: M3ModelUniforms::from_matrix(vp.world_matrix),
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
                            pos: vp.world_pos,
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

            self.proj_sprites.update(
                device,
                queue,
                &mut self.billboard_renderer,
                map,
                snap,
                interp_prev,
                &self.prev_proj_lookup,
                alpha,
                cam_eye,
                cam_target,
                cull_radius_sq,
                Some(camera_frustum),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_effects(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        prev_snapshot: Option<&M3SimSnapshot>,
        alpha: f32,
        cam_eye: [f32; 3],
        cam_target: [f32; 3],
        cull_radius_sq: f32,
        sim_tick: u32,
        rewound: bool,
        stepped: bool,
        t_sec: f32,
        ragdolls: Option<&M3RagdollManager>,
        pending_visual_lpgrs: &[PendingVisualLpgr],
        dynamic_lpgrs: &mut Vec<DynamicBoneEffect>,
        candidate_lights: &mut Vec<(f32, PointLight)>,
    ) {
        if rewound {
            self.extinguished_lpgrs.clear();
            self.active_projectiles.clear();
            self.last_lpgr_spawn_id = 0;
            self.dynamic_effects.reset();
        }
        self.last_lpgr_tick = sim_tick;

        for ev in pending_visual_lpgrs {
            let owner_color = ev
                .unit_tag
                .and_then(|ut| self.unit_team_colors(&map.archive, ut).0);
            let chain =
                std::sync::Arc::clone(self.lpgr_cache.entry(ev.lpgr_tag).or_insert_with(|| {
                    std::sync::Arc::new(walk_lpgr_chain(&map.archive, ev.lpgr_tag))
                }));
            self.dynamic_effects.spawn_detached(
                &map.archive,
                &map.mesh.mesh,
                ev.world_pos,
                ev.facing,
                &chain,
                owner_color,
                ev.seed,
                false,
                None,
            );
        }

        if let Some(snap) = snapshot {
            let mut spawned_lpgr_tags_this_step =
                std::mem::take(&mut self.scratch_spawned_lpgr_tags);
            spawned_lpgr_tags_this_step.clear();
            for ev in &snap.lpgr_spawns {
                if ev.id <= self.last_lpgr_spawn_id {
                    continue;
                }
                self.last_lpgr_spawn_id = ev.id;
                let world_pos = m3_fixed_to_world(&map.mesh.mesh, ev.x, ev.y, ev.z);
                let owner_color = ev
                    .unit_tag
                    .and_then(|ut| self.unit_team_colors(&map.archive, ut).0);
                let chain =
                    std::sync::Arc::clone(self.lpgr_cache.entry(ev.lpgr_tag).or_insert_with(
                        || std::sync::Arc::new(walk_lpgr_chain(&map.archive, ev.lpgr_tag)),
                    ));
                let seed = self.next_detached_seed;
                self.next_detached_seed = self.next_detached_seed.wrapping_add(1);
                let target_bounds =
                    ev.target_bounds
                        .map(|tb| mandrake_m3_render::LpgrTargetBounds {
                            origin_fixed: tb.origin,
                            radius: tb.radius,
                            min_z: tb.min_z,
                            max_z: tb.max_z,
                        });
                self.dynamic_effects.spawn_detached(
                    &map.archive,
                    &map.mesh.mesh,
                    world_pos,
                    ev.facing,
                    &chain,
                    owner_color,
                    seed,
                    ev.start_fade_out,
                    target_bounds,
                );
                spawned_lpgr_tags_this_step.push(ev.lpgr_tag);
            }

            let interp_prev = prev_snapshot.filter(|ps| ps.tick < snap.tick);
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
            let rebuild_active = stepped
                || rewound
                || (self.active_projectiles.is_empty() && !snap.projectiles.is_empty());
            let mut next_projectiles = if rebuild_active {
                let mut m = std::mem::take(&mut self.scratch_next_projectiles);
                m.clear();
                Some(m)
            } else {
                None
            };
            for (proj_idx, p) in snap.projectiles.iter().enumerate() {
                let contrail_lpgr = self.resolve_proj_contrail_lpgr(&map.archive, p.proj_tag);
                if next_projectiles.is_none() && contrail_lpgr.is_none() {
                    continue;
                }
                let prev_p = interp_prev.and_then(|ps| {
                    let &pi = self.prev_proj_lookup.get(&p.object_index)?;
                    ps.projectiles.get(pi).filter(|pp| {
                        pp.proj_tag == p.proj_tag && pp.object_generation == p.object_generation
                    })
                });
                let world_pos = ragdolls
                    .and_then(|rm| rm.sim_gib_tumbler_pos((p.object_index, p.object_generation)))
                    .unwrap_or_else(|| {
                        interpolate_projectile_transform(&map.mesh.mesh, prev_p, p, alpha).pos
                    });
                let (pcol, _) = p
                    .unit_tag
                    .map_or((None, None), |ut| self.unit_team_colors(&map.archive, ut));
                if let Some(next_map) = next_projectiles.as_mut() {
                    next_map.insert(p.object_index, (p.proj_tag, world_pos, pcol));
                }
                if let Some(lpgr_tag) = contrail_lpgr {
                    let dx = world_pos[0] - cam_target[0];
                    let dz = world_pos[2] - cam_target[2];
                    if dx * dx + dz * dz <= cull_radius_sq {
                        let contrail_owner = if p.skelmodel_id != 0 {
                            DynamicEffectOwner::SkelModel(p.skelmodel_id)
                        } else {
                            DynamicEffectOwner::Projectile(p.object_index)
                        };
                        let contrail_seed = if p.skelmodel_id != 0 {
                            p.skelmodel_id as usize
                        } else {
                            proj_idx
                        };
                        dynamic_lpgrs.push(DynamicBoneEffect {
                            owner: contrail_owner,
                            slot: 0x2000,
                            pos: world_pos,
                            tag: BoneEffectTag::Lpgr(lpgr_tag),
                            phase: (contrail_seed as f32) * 1.37 + 0.19,
                            owner_color: pcol,
                        });
                    }
                }
            }
            if let Some(next_map) = next_projectiles {
                if stepped {
                    let mut prev_active = std::mem::take(&mut self.active_projectiles);
                    for (obj_idx, (proj_tag, last_pos, owner_color)) in prev_active.drain() {
                        if next_map.contains_key(&obj_idx) {
                            continue;
                        }
                        let Some(lpgr_tag) =
                            self.resolve_proj_detonation_lpgr(&map.archive, proj_tag)
                        else {
                            continue;
                        };
                        if spawned_lpgr_tags_this_step.contains(&lpgr_tag) {
                            continue;
                        }
                        let chain =
                            std::sync::Arc::clone(self.lpgr_cache.entry(lpgr_tag).or_insert_with(
                                || std::sync::Arc::new(walk_lpgr_chain(&map.archive, lpgr_tag)),
                            ));
                        let seed = self.next_detached_seed;
                        self.next_detached_seed = self.next_detached_seed.wrapping_add(1);
                        self.dynamic_effects.spawn_detached(
                            &map.archive,
                            &map.mesh.mesh,
                            last_pos,
                            0,
                            &chain,
                            owner_color,
                            seed,
                            false,
                            None,
                        );
                    }
                    self.scratch_next_projectiles = prev_active;
                } else {
                    self.scratch_next_projectiles = std::mem::take(&mut self.active_projectiles);
                    self.scratch_next_projectiles.clear();
                }
                self.active_projectiles = next_map;
            }
            self.scratch_spawned_lpgr_tags = spawned_lpgr_tags_this_step;
        }

        let mut dynamic_emitters = std::mem::take(&mut self.scratch_dynamic_emitters);
        dynamic_emitters.clear();
        let mut lpgr_lights = std::mem::take(&mut self.scratch_lpgr_lights);
        lpgr_lights.clear();
        for eff in dynamic_lpgrs.drain(..) {
            let pos = eff.pos;
            let phase = eff.phase;
            let owner_color = eff.owner_color;
            match eff.tag {
                BoneEffectTag::Loli(loli_id) => {
                    if let Some((lp, flickers)) = self.resolve_loli_light(&map.archive, loli_id) {
                        let mut intensity = lp.intensity;
                        if flickers {
                            intensity *= flicker_multiplier(t_sec, phase);
                        }
                        let pl = PointLight {
                            pos: [pos[0], pos[1], pos[2], lp.radius_cells],
                            color: [lp.color[0], lp.color[1], lp.color[2], intensity],
                        };
                        candidate_lights.push((light_sort_key(&pl, cam_target), pl));
                    }
                }
                BoneEffectTag::Lpgr(lpgr_tag) => {
                    let chain =
                        std::sync::Arc::clone(self.lpgr_cache.entry(lpgr_tag).or_insert_with(
                            || std::sync::Arc::new(walk_lpgr_chain(&map.archive, lpgr_tag)),
                        ));
                    for (chain_idx, desc) in chain.sprites.iter().copied().enumerate() {
                        let key = (eff.owner, lpgr_tag, eff.slot, chain_idx);
                        if self.extinguished_lpgrs.contains(&key) {
                            continue;
                        }
                        dynamic_emitters.push(DynamicLpgrInput {
                            key,
                            world_pos: pos,
                            desc,
                            phase,
                            owner_color,
                        });
                    }
                    if !chain.lights.is_empty() {
                        let z_offset = chain.z_offset;
                        lpgr_lights.push((
                            (eff.owner, lpgr_tag, eff.slot),
                            pos,
                            z_offset,
                            phase,
                            chain,
                        ));
                    }
                }
            }
        }

        self.dynamic_effects.update(
            device,
            queue,
            &mut self.billboard_renderer,
            &map.archive,
            &map.mesh.mesh,
            &dynamic_emitters,
            &mut self.extinguished_lpgrs,
            cam_eye,
            cam_target,
            sim_tick,
            alpha,
        );
        self.scratch_dynamic_emitters = dynamic_emitters;

        for ((owner, lpgr_tag, slot), pos, _chain_z_offset, phase, chain) in lpgr_lights.drain(..) {
            for light in &chain.lights {
                if let Some(chain_idx) = light.sprite_idx
                    && self
                        .extinguished_lpgrs
                        .contains(&(owner, lpgr_tag, slot, chain_idx))
                {
                    continue;
                }
                if let Some((lp, flickers)) = self.resolve_loli_light(&map.archive, light.loli_tag)
                {
                    let mut intensity = lp.intensity * 1.45;
                    if flickers {
                        intensity *= flicker_multiplier(t_sec, phase);
                    }
                    let pl = PointLight {
                        pos: [
                            pos[0],
                            pos[1] + light.z_offset + 0.25,
                            pos[2],
                            lp.radius_cells,
                        ],
                        color: [lp.color[0], lp.color[1], lp.color[2], intensity],
                    };
                    candidate_lights.push((light_sort_key(&pl, cam_target), pl));
                }
            }
        }
        self.scratch_lpgr_lights = lpgr_lights;
        let mut detached_lights = std::mem::take(&mut self.scratch_detached_lights);
        detached_lights.clear();
        detached_lights.extend(self.dynamic_effects.detached_lights());
        for (pos, z_offset, phase, loli_id, fade_scale) in detached_lights.drain(..) {
            if let Some((lp, flickers)) = self.resolve_loli_light(&map.archive, loli_id) {
                let mut intensity = lp.intensity * 1.45 * fade_scale;
                if flickers {
                    intensity *= flicker_multiplier(t_sec, phase);
                }
                let pl = PointLight {
                    pos: [pos[0], pos[1] + z_offset + 0.25, pos[2], lp.radius_cells],
                    color: [lp.color[0], lp.color[1], lp.color[2], intensity],
                };
                candidate_lights.push((light_sort_key(&pl, cam_target), pl));
            }
        }
        self.scratch_detached_lights = detached_lights;
        if let Some(effects) = self.effects.as_mut() {
            if snapshot.is_some() {
                effects.instances_buf.clear();
            } else {
                effects.update(
                    device,
                    queue,
                    &mut self.billboard_renderer,
                    &map.mesh.mesh,
                    sim_tick,
                    alpha,
                    cam_target,
                    cull_radius_sq,
                );
            }
        }
        if let Some(grsp) = self.grsp.as_mut() {
            grsp.update(
                device,
                queue,
                &mut self.billboard_renderer,
                &map.mesh.mesh,
                cam_target,
            );
        }
        if let Some(rain) = self.weather_rain.as_mut() {
            rain.update(
                device,
                queue,
                &mut self.billboard_renderer,
                &map.mesh.mesh,
                cam_eye,
                cam_target,
                sim_tick,
                alpha,
                snapshot,
            );
        }
    }

    fn update_lights(
        &self,
        queue: &wgpu::Queue,
        camera_frustum: &Frustum,
        uniforms: &mut SceneUniforms,
        candidate_lights: &mut Vec<(f32, PointLight)>,
    ) {
        candidate_lights.retain(|(_, pl)| {
            pl.pos[3] > 0.001
                && camera_frustum.intersects_sphere([pl.pos[0], pl.pos[1], pl.pos[2]], pl.pos[3])
        });
        candidate_lights.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut active_lights: Vec<PointLight> =
            Vec::with_capacity(mandrake_m3_render::model::M3_MAX_LOCAL_LIGHTS);
        for (_, pl) in candidate_lights.drain(..) {
            if active_lights.len() >= mandrake_m3_render::model::M3_MAX_LOCAL_LIGHTS {
                break;
            }
            let duplicate = active_lights.iter().any(|existing| {
                (existing.pos[0] - pl.pos[0]).abs() < 0.05
                    && (existing.pos[1] - pl.pos[1]).abs() < 0.05
                    && (existing.pos[2] - pl.pos[2]).abs() < 0.05
                    && (existing.pos[3] - pl.pos[3]).abs() < 0.05
            });
            if duplicate {
                continue;
            }
            active_lights.push(pl);
        }
        self.m3_model_renderer
            .update_local_lights(queue, &active_lights);
        if let Some(detail) = self.m3_detail.as_ref() {
            detail.update_local_lights(queue, &active_lights);
        }
        let scene_light_count = active_lights.len().min(mandrake_render::MAX_LIGHTS);
        if scene_light_count > 0 {
            uniforms.lights[..scene_light_count]
                .copy_from_slice(&active_lights[..scene_light_count]);
            uniforms.ambient_tint = [1.0, 1.0, 1.0, 1.0];
            uniforms.light_params[0] = scene_light_count as u32;
        }
        self.terrain_renderer.update_uniforms(queue, uniforms);
    }

    pub(super) fn set_target_object_highlight(&mut self, highlight: Option<M3SelectionUnitDraw>) {
        self.target_object_highlight = highlight;
    }

    pub(super) fn set_show_all_status_bars(&mut self, show: bool) {
        self.show_all_status_bars = show;
    }

    fn selection_bounds_for_unit(
        &mut self,
        archive: &TagArchive,
        skmd_tag: Option<FourCC>,
        skmd_part: u16,
        mons_tag: FourCC,
        fallback_radius: f32,
    ) -> (f32, f32) {
        let resolved_skmd = skmd_tag.or_else(|| {
            *self.mons_selection_skmd.entry(mons_tag).or_insert_with(|| {
                tag_data(archive, b"mons", mons_tag)
                    .and_then(|raw| mandrake_tag::m3::M3MonsterVisuals::from_bytes(&raw).ok())
                    .and_then(|vis| vis.skmd_tag)
            })
        });
        if let Some(skmd_id) = resolved_skmd {
            let parts = self
                .skmd_selection_bounds
                .entry(skmd_id)
                .or_insert_with(|| {
                    tag_data(archive, b"skmd", skmd_id)
                        .map(|raw| parse_skmd_selection_bounds(&raw))
                        .unwrap_or_default()
                });
            if let Some(&(sel_r, sel_h)) =
                parts.get(usize::from(skmd_part)).or_else(|| parts.first())
                && sel_r > 0.0
            {
                let height = if sel_h > 0.0 { sel_h } else { sel_r * 1.75 };
                return (sel_r, height);
            }
        }
        let radius = fallback_radius.max(0.45);
        (radius, radius * 1.75)
    }

    #[allow(clippy::too_many_arguments)]
    fn update_selection_rings(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        hud_state: &M3HudState,
        ground_markers: &[M3GroundMarkerDraw],
        camera_yaw: f32,
        t_sec: f32,
    ) {
        if let Some(gm) = self.ground_markers.as_mut() {
            gm.update(device, queue, &map.mesh.mesh, ground_markers);
        }
        if self.selection_rings.is_some() {
            self.scratch_unit_selection_extras.clear();
            if let Some(snap) = snapshot {
                self.scratch_unit_selection_extras.extend(
                    snap.monsters
                        .iter()
                        .filter(|m| m.active && !monster_is_hidden_submerged_enemy(m))
                        .map(|m| UnitSelectionExtra {
                            mana_fraction: m.mana_fraction,
                            floats: m.floats,
                            alive: m.alive,
                            skmd_tag: m.skmd_tag,
                            skmd_part: m.skmd_part,
                        }),
                );
            }
            let extras_aligned = self.scratch_unit_selection_extras.len() == hud_state.units.len();
            self.scratch_selection_units.clear();
            for (idx, u) in hud_state.units.iter().enumerate() {
                if u.is_ambient || (u.submerged && u.team != 0) {
                    continue;
                }
                let extra = if extras_aligned {
                    self.scratch_unit_selection_extras[idx]
                } else {
                    UnitSelectionExtra {
                        mana_fraction: None,
                        floats: false,
                        alive: true,
                        skmd_tag: None,
                        skmd_part: 0,
                    }
                };
                let show_status_bars = self.show_all_status_bars
                    && u.team == 0
                    && extra.alive
                    && u.health_fraction > 0.0;
                if !(u.selected || u.hovered || show_status_bars) {
                    continue;
                }
                let team_kind = match u.team {
                    0 if u.controllable => M3SelectionTeamKind::ControllableAlly,
                    0 => M3SelectionTeamKind::UncontrollableAlly,
                    1 => M3SelectionTeamKind::Enemy,
                    _ => M3SelectionTeamKind::UncontrollableAlly,
                };
                let (radius_cells, height_cells) = self.selection_bounds_for_unit(
                    &map.archive,
                    extra.skmd_tag,
                    extra.skmd_part,
                    u.mons_tag,
                    u.radius_cells,
                );
                self.scratch_selection_units.push(M3SelectionUnitDraw {
                    cell_xy: [u.cell_pos.0, u.cell_pos.1],
                    radius_cells,
                    height_cells,
                    team_kind,
                    selected: u.selected,
                    hovered: u.hovered,
                    show_status_bars,
                    // M3SelectionUnitDraw.submerged controls include_water on vitality columns,
                    // which the original engine enables for floating units rather than submerged ones.
                    submerged: extra.floats,
                    health_fraction: Some(u.health_fraction),
                    mana_fraction: extra.mana_fraction,
                });
            }
            if let Some(hl) = self.target_object_highlight {
                self.scratch_selection_units.push(hl);
            }
            if let Some(sr) = self.selection_rings.as_mut() {
                sr.update(
                    device,
                    queue,
                    &map.mesh.mesh,
                    &self.scratch_selection_units,
                    camera_yaw,
                    M3SelectionAnimState::at_elapsed_secs(t_sec),
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_main_pass(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        shadow_uniforms: &M3ShadowMapUniforms,
        static_batches: &[M3InstancedBatch<'_>],
        static_occluder_batches: &[M3InstancedBatch<'_>],
        dynamic_batches: &[M3InstancedBatch<'_>],
        shadow_dynamic_batches: &[M3InstancedBatch<'_>],
        translucent_batches: &[M3InstancedBatch<'_>],
    ) {
        let terrain_vb = self
            .lowered_terrain_vb
            .as_ref()
            .unwrap_or(&self.terrain_mesh.vertex_buffer);
        // Static structures have their ground darkening baked into the landscape lightmap;
        // swaying trees and dynamic actors cast projected shadow-map silhouettes onto terrain
        // and onto static structures, occluded by terrain and static geometry.
        self.shadow_map.upload_uniforms(queue, shadow_uniforms);
        let static_buf = self.static_instance_buffer.buffer();
        let static_occ_buf = self.static_occluder_instance_buffer.buffer();
        let dynamic_buf = self.dynamic_instance_buffer.buffer();
        if !shadow_dynamic_batches.is_empty() {
            let occluder_key = M3StaticOccluderKey::new(
                shadow_uniforms.light_view_proj,
                self.applied_mesh_height_epoch,
                self.terrain_mesh.num_indices,
                self.static_occluder_manifest_epoch,
            );
            self.shadow_map.render_static_occluders_cached(
                encoder,
                occluder_key,
                &self.terrain_mesh,
                terrain_vb,
                static_occ_buf,
                static_occluder_batches,
            );
        }
        self.shadow_map
            .render_shadow_map(encoder, dynamic_buf, shadow_dynamic_batches);

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Myth III Main Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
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

            if let Some(detail) = &self.m3_detail {
                detail.render_terrain(
                    &mut pass,
                    &self.terrain_renderer,
                    &self.terrain_mesh,
                    self.landscape_tex.as_ref().map(|t| &t.bind_group),
                    terrain_vb,
                );
            } else {
                self.terrain_renderer.render_terrain_with(
                    &mut pass,
                    &self.terrain_mesh,
                    self.landscape_tex.as_ref().map(|t| &t.bind_group),
                    terrain_vb,
                );
            }

            self.shadow_map.draw_on_terrain(
                &mut pass,
                &self.terrain_renderer.uniform_bind_group,
                &self.terrain_mesh,
                terrain_vb,
            );

            self.m3_model_renderer.draw_instanced_groups(
                &mut pass,
                &self.terrain_renderer.uniform_bind_group,
                &[(static_buf, static_batches), (dynamic_buf, dynamic_batches)],
            );
            self.shadow_map.draw_on_models(
                &mut pass,
                &self.terrain_renderer.uniform_bind_group,
                static_buf,
                static_batches,
            );
            self.m3_model_renderer.draw_instanced_translucent(
                &mut pass,
                &self.terrain_renderer.uniform_bind_group,
                dynamic_buf,
                translucent_batches,
            );
        }
    }

    fn encode_billboard_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        interface: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) {
        let has_water = self.water.is_some();
        let has_grsp = self
            .grsp
            .as_ref()
            .is_some_and(|g| g.instances_buf.as_slice().is_some());
        let has_effects = self
            .effects
            .as_ref()
            .is_some_and(|e| e.instances_buf.as_slice().is_some());
        let has_dynamic_effects = self.dynamic_effects.instances_buf.as_slice().is_some()
            && self.dynamic_effects.atlas.is_some();
        let has_proj_sprites = self.proj_sprites.instances_buf.as_slice().is_some()
            && self.proj_sprites.atlas.is_some();
        let has_lightning = self.lightning.as_ref().is_some_and(|l| l.has_vertices());
        let has_rain = self
            .weather_rain
            .as_ref()
            .is_some_and(|r| r.instances_buf.as_slice().is_some());
        let has_ground_markers = self
            .ground_markers
            .as_ref()
            .is_some_and(|gm| gm.has_vertices());
        let has_selection_rings = self
            .selection_rings
            .as_ref()
            .is_some_and(|sr| sr.has_vertices());
        if has_water
            || has_grsp
            || has_effects
            || has_dynamic_effects
            || has_proj_sprites
            || has_lightning
            || has_rain
            || has_ground_markers
            || has_selection_rings
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Myth III Billboards Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: interface,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(water) = &self.water {
                water.draw(&mut pass, &self.terrain_renderer.uniform_bind_group);
            }
            if let Some(gm) = &self.ground_markers
                && gm.has_vertices()
            {
                gm.draw(&mut pass, &self.terrain_renderer.uniform_bind_group);
            }
            if let Some(sr) = &self.selection_rings
                && sr.has_vertices()
            {
                sr.draw(&mut pass, &self.terrain_renderer.uniform_bind_group);
            }
            if let Some(grsp) = &self.grsp
                && let Some((buf, count)) = grsp.instances_buf.as_slice()
            {
                self.billboard_renderer.render(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    Some(&grsp.atlas.bind_group),
                    buf,
                    count,
                );
            }
            if let Some(effects) = &self.effects
                && let Some((buf, count)) = effects.instances_buf.as_slice()
            {
                self.billboard_renderer.render(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    Some(&effects.atlas.bind_group),
                    buf,
                    count,
                );
            }
            if let (Some(atlas), Some((buf, count))) = (
                self.dynamic_effects.atlas.as_ref(),
                self.dynamic_effects.instances_buf.as_slice(),
            ) {
                crate::render_passes::SpriteAtlases { atlas, team: None }.for_each_run(
                    &self.dynamic_effects.scratch_instances,
                    0..count,
                    |bg, range| {
                        self.billboard_renderer.render_range(
                            &mut pass,
                            Some(&self.terrain_renderer.uniform_bind_group),
                            Some(bg),
                            buf,
                            range,
                        );
                    },
                );
            }
            if let (Some(atlas), Some((buf, count))) = (
                self.proj_sprites.atlas.as_ref(),
                self.proj_sprites.instances_buf.as_slice(),
            ) {
                crate::render_passes::SpriteAtlases { atlas, team: None }.for_each_run(
                    &self.proj_sprites.scratch_instances,
                    0..count,
                    |bg, range| {
                        self.billboard_renderer.render_range(
                            &mut pass,
                            Some(&self.terrain_renderer.uniform_bind_group),
                            Some(bg),
                            buf,
                            range,
                        );
                    },
                );
            }
            if let Some(lightning) = &self.lightning
                && lightning.has_vertices()
            {
                lightning
                    .renderer
                    .draw(&mut pass, &self.terrain_renderer.uniform_bind_group);
            }
            if let Some(rain) = &self.weather_rain
                && let Some((buf, count)) = rain.instances_buf.as_slice()
            {
                self.billboard_renderer.render(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    Some(&rain.atlas.bind_group),
                    buf,
                    count,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_scaled(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        interface: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        scene_scale: Option<&mandrake_render::SceneScaleTarget>,
        ui: UiScale,
        ui_filter: Option<UiFilter>,
        camera: &Camera,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        prev_snapshot: Option<&M3SimSnapshot>,
        alpha: f32,
        hud_state: &M3HudState,
        ground_markers: &[M3GroundMarkerDraw],
        sim_tick: u32,
        mut ragdolls: Option<&mut M3RagdollManager>,
    ) -> usize {
        self.render_frame_id = self.render_frame_id.wrapping_add(1);
        let frame_id = self.render_frame_id;
        let alpha = alpha.clamp(0.0, 1.0);
        let (width, height) = ui.window;
        let (scene_w, scene_h) =
            scene_scale.map_or((width, height), mandrake_render::SceneScaleTarget::size);
        let aspect = width as f32 / height.max(1) as f32;
        let t_sec = (sim_tick as f32 - (1.0 - alpha)).max(0.0) / 30.0;

        if let Some(water) = self.water.as_mut() {
            water.update_time(queue, t_sec);
        }

        if let Some(snap) = snapshot
            && snap.mesh_height_epoch != self.applied_mesh_height_epoch
            && !snap.mesh_cell_heights.is_empty()
        {
            let updates: Vec<(usize, i32, i16)> = snap
                .mesh_cell_heights
                .iter()
                .map(|c| (c.cell_index, c.render_height, c.media_height))
                .collect();
            let verts = self.lowered_terrain_verts.get_or_insert_with(|| {
                M3WaterRenderer::build_lowered_terrain_vertices(&self.terrain_mesh, &map.mesh.mesh)
            });
            let dirty_range =
                M3WaterRenderer::patch_terrain_ripple_heights(verts, &map.mesh.mesh, &updates);
            if let Some(vb) = self.lowered_terrain_vb.as_ref() {
                if let Some((start, end)) = dirty_range {
                    M3WaterRenderer::upload_terrain_ripple_slice(queue, vb, verts, start, end);
                }
            } else {
                self.lowered_terrain_vb = Some(
                    M3WaterRenderer::create_lowered_terrain_buffer_from_vertices(device, verts),
                );
            }
            if let Some(water) = self.water.as_mut() {
                water.patch_ripple_heights(queue, &map.mesh.mesh, &updates);
            }
            self.applied_mesh_height_epoch = snap.mesh_height_epoch;
        }

        let cam_target = camera.target;
        let cull_radius = BASE_MODEL_CULL_RADIUS.max(camera.distance * 2.5);
        let cull_radius_sq = cull_radius * cull_radius;

        let mut uniforms = SceneUniforms::from_camera(camera, aspect)
            .with_viewport(scene_w, scene_h)
            .with_fog(&self.fog);
        let shadow_extent = (camera.distance * 1.15).clamp(6.0, 32.0);
        let shadow_uniforms =
            self.shadow_map
                .compute_uniforms(&map.light, cam_target, shadow_extent);
        let camera_frustum = Frustum::from_view_proj(uniforms.view_proj);
        let shadow_frustum = Frustum::from_view_proj(shadow_uniforms.light_view_proj);
        let cam_eye = [
            uniforms.camera_pos[0],
            uniforms.camera_pos[1],
            uniforms.camera_pos[2],
        ];
        let mut candidate_lights = std::mem::take(&mut self.scratch_candidate_lights);
        candidate_lights.clear();
        self.collect_base_lights(map, snapshot, cam_target, t_sec, &mut candidate_lights);

        let mut visible_scenery = std::mem::take(&mut self.scratch_visible_scenery);
        visible_scenery.clear();
        let mut shadow_static = std::mem::take(&mut self.scratch_shadow_static);
        shadow_static.clear();
        let mut visible_dynamic = std::mem::take(&mut self.scratch_visible_dynamic);
        visible_dynamic.clear();
        let mut shadow_dynamic = std::mem::take(&mut self.scratch_shadow_dynamic);
        shadow_dynamic.clear();
        let mut visible_translucent = std::mem::take(&mut self.scratch_visible_translucent);
        visible_translucent.clear();
        let mut dynamic_lpgrs = std::mem::take(&mut self.scratch_dynamic_lpgrs);
        dynamic_lpgrs.clear();

        let rewound = sim_tick < self.last_lpgr_tick;
        let stepped = sim_tick > self.last_lpgr_tick;

        let mut pending_visual_lpgrs = std::mem::take(&mut self.scratch_pending_visual_lpgrs);
        pending_visual_lpgrs.clear();
        self.collect_visible_models(
            device,
            queue,
            map,
            snapshot,
            prev_snapshot,
            alpha,
            cam_eye,
            cam_target,
            cull_radius_sq,
            &camera_frustum,
            &shadow_frustum,
            sim_tick,
            frame_id,
            rewound,
            ragdolls.as_deref_mut(),
            &mut visible_scenery,
            &mut shadow_static,
            &mut visible_dynamic,
            &mut shadow_dynamic,
            &mut visible_translucent,
            &mut dynamic_lpgrs,
            &mut pending_visual_lpgrs,
        );

        self.update_effects(
            device,
            queue,
            map,
            snapshot,
            prev_snapshot,
            alpha,
            [
                uniforms.camera_pos[0],
                uniforms.camera_pos[1],
                uniforms.camera_pos[2],
            ],
            cam_target,
            cull_radius_sq,
            sim_tick,
            rewound,
            stepped,
            t_sec,
            ragdolls.as_deref(),
            &pending_visual_lpgrs,
            &mut dynamic_lpgrs,
            &mut candidate_lights,
        );
        self.scratch_pending_visual_lpgrs = pending_visual_lpgrs;
        self.scratch_dynamic_lpgrs = dynamic_lpgrs;

        self.update_lights(queue, &camera_frustum, &mut uniforms, &mut candidate_lights);
        self.scratch_candidate_lights = candidate_lights;

        self.update_selection_rings(
            device,
            queue,
            map,
            snapshot,
            hud_state,
            ground_markers,
            camera.yaw,
            t_sec,
        );
        if let Some(lightning) = self.lightning.as_mut() {
            if let Some(snap) = snapshot {
                let cam_pos = [
                    uniforms.camera_pos[0],
                    uniforms.camera_pos[1],
                    uniforms.camera_pos[2],
                ];
                lightning.update(device, queue, &map.mesh.mesh, &snap.lightning, cam_pos);
            } else {
                lightning.clear();
            }
        }

        let mut static_uniforms = std::mem::take(&mut self.scratch_static_uniforms);
        static_uniforms.clear();
        let mut static_specs = std::mem::take(&mut self.scratch_static_batch_specs);
        static_specs.clear();
        pack_instanced_batches(
            &mut visible_scenery,
            true,
            &mut static_uniforms,
            &mut static_specs,
        );
        if static_uniforms != self.uploaded_static_uniforms {
            self.static_instance_buffer
                .upload(device, queue, &static_uniforms);
            self.uploaded_static_uniforms.clear();
            self.uploaded_static_uniforms
                .extend_from_slice(&static_uniforms);
            self.static_upload_count = self.static_upload_count.wrapping_add(1);
        }

        let mut static_occluder_uniforms =
            std::mem::take(&mut self.scratch_static_occluder_uniforms);
        static_occluder_uniforms.clear();
        let mut static_occluder_specs =
            std::mem::take(&mut self.scratch_static_occluder_batch_specs);
        static_occluder_specs.clear();
        pack_instanced_batches(
            &mut shadow_static,
            true,
            &mut static_occluder_uniforms,
            &mut static_occluder_specs,
        );
        let static_occ_has_dynamic_arena = static_occluder_specs
            .iter()
            .any(|s| matches!(s.pose_ref, PoseBufferRef::DynamicArena(_)));
        let static_occ_uniforms_changed =
            static_occluder_uniforms != self.uploaded_static_occluder_uniforms;
        if static_occ_uniforms_changed {
            self.static_occluder_instance_buffer
                .upload(device, queue, &static_occluder_uniforms);
            self.uploaded_static_occluder_uniforms.clear();
            self.uploaded_static_occluder_uniforms
                .extend_from_slice(&static_occluder_uniforms);
        }
        if static_occ_uniforms_changed
            || static_occluder_specs != self.uploaded_static_occluder_specs
            || static_occ_has_dynamic_arena
        {
            self.uploaded_static_occluder_specs.clear();
            self.uploaded_static_occluder_specs
                .extend_from_slice(&static_occluder_specs);
            self.static_occluder_manifest_epoch =
                self.static_occluder_manifest_epoch.wrapping_add(1);
        }

        let mut dynamic_uniforms = std::mem::take(&mut self.scratch_dynamic_uniforms);
        dynamic_uniforms.clear();
        let mut dynamic_specs = std::mem::take(&mut self.scratch_dynamic_batch_specs);
        dynamic_specs.clear();
        let mut shadow_dynamic_specs = std::mem::take(&mut self.scratch_shadow_dynamic_batch_specs);
        shadow_dynamic_specs.clear();
        let mut translucent_specs = std::mem::take(&mut self.scratch_translucent_batch_specs);
        translucent_specs.clear();
        pack_instanced_batches(
            &mut visible_dynamic,
            true,
            &mut dynamic_uniforms,
            &mut dynamic_specs,
        );
        pack_instanced_batches(
            &mut shadow_dynamic,
            true,
            &mut dynamic_uniforms,
            &mut shadow_dynamic_specs,
        );
        pack_instanced_batches(
            &mut visible_translucent,
            false,
            &mut dynamic_uniforms,
            &mut translucent_specs,
        );
        self.dynamic_instance_buffer
            .upload(device, queue, &dynamic_uniforms);

        if !self.dynamic_vertex_buffer.is_empty()
            && self.scratch_arena_manifest != self.uploaded_arena_manifest
        {
            self.dynamic_vertex_buffer.upload(device, queue);
            self.uploaded_arena_manifest.clear();
            self.uploaded_arena_manifest
                .extend_from_slice(&self.scratch_arena_manifest);
        }

        let dynamic_vb = self.dynamic_vertex_buffer.buffer();
        let resolve_batches = |specs: &[InstancedBatchSpec]| -> Vec<M3InstancedBatch<'_>> {
            let mut out = Vec::with_capacity(specs.len());
            for spec in specs {
                let cached = &self.skmd_cache[spec.skmd_idx];
                let vb_and_offset = match spec.pose_ref {
                    PoseBufferRef::Cached(pose_key) => cached
                        .pose_cache
                        .get(&pose_key)
                        .map(|pose| (&pose.buffer, 0u64)),
                    PoseBufferRef::DynamicArena(byte_offset) => Some((dynamic_vb, byte_offset)),
                };
                if let (Some(part), Some((vb, vertex_offset))) =
                    (cached.parts.get(spec.part_idx), vb_and_offset)
                {
                    out.push(M3InstancedBatch {
                        part: &part.gpu,
                        vertex_buffer: vb,
                        vertex_offset,
                        instances: spec.start..spec.end,
                    });
                }
            }
            out
        };
        let occluder_key = M3StaticOccluderKey::new(
            shadow_uniforms.light_view_proj,
            self.applied_mesh_height_epoch,
            self.terrain_mesh.num_indices,
            self.static_occluder_manifest_epoch,
        );
        let static_batches = resolve_batches(&static_specs);
        let static_occluder_batches = if self.shadow_map.is_static_occluder_cached(occluder_key) {
            Vec::new()
        } else {
            resolve_batches(&static_occluder_specs)
        };
        let dynamic_batches = resolve_batches(&dynamic_specs);
        let shadow_dynamic_batches = resolve_batches(&shadow_dynamic_specs);
        let translucent_batches = resolve_batches(&translucent_specs);

        let (scene_color, scene_interface, scene_depth) = match scene_scale {
            Some(scaled) => (
                scaled.color_view(),
                scaled.interface_view(),
                scaled.depth_view(),
            ),
            None => (color, interface, depth),
        };
        self.encode_main_pass(
            queue,
            encoder,
            scene_color,
            scene_depth,
            &shadow_uniforms,
            &static_batches,
            &static_occluder_batches,
            &dynamic_batches,
            &shadow_dynamic_batches,
            &translucent_batches,
        );
        self.encode_billboard_pass(encoder, scene_interface, scene_depth);
        if let Some(scaled) = scene_scale {
            scaled.blit(encoder, color);
        }

        let draw_count = static_batches.len() + dynamic_batches.len() + translucent_batches.len();
        drop(static_batches);
        drop(static_occluder_batches);
        drop(dynamic_batches);
        drop(shadow_dynamic_batches);
        drop(translucent_batches);
        self.scratch_visible_scenery = visible_scenery;
        self.scratch_shadow_static = shadow_static;
        self.scratch_visible_dynamic = visible_dynamic;
        self.scratch_shadow_dynamic = shadow_dynamic;
        self.scratch_visible_translucent = visible_translucent;
        self.scratch_static_uniforms = static_uniforms;
        self.scratch_static_occluder_uniforms = static_occluder_uniforms;
        self.scratch_dynamic_uniforms = dynamic_uniforms;
        self.scratch_static_batch_specs = static_specs;
        self.scratch_static_occluder_batch_specs = static_occluder_specs;
        self.scratch_dynamic_batch_specs = dynamic_specs;
        self.scratch_shadow_dynamic_batch_specs = shadow_dynamic_specs;
        self.scratch_translucent_batch_specs = translucent_specs;

        self.hud.render(
            device, queue, encoder, interface, ui, ui_filter, camera, hud_state,
        );

        draw_count
    }
}

#[cfg(test)]
mod tests {

    use mandrake_m3_sim::M3ProjectileSnapshot;

    use crate::headless_render::headless_device;

    use super::super::scene::*;

    #[test]
    fn pack_instanced_batches_sorts_opaque_by_alpha_and_merges_identical_meshes() {
        let m = |tx: f32| {
            let mut mat = [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [tx, 0.0, 0.0, 1.0],
            ];
            mat[3][0] = tx;
            M3ModelUniforms::from_matrix(mat)
        };
        let k0 = SkmdPoseKey {
            part_idx: 0,
            anim_index: Some(0),
            q_frame: 0,
        };
        let k1 = SkmdPoseKey {
            part_idx: 0,
            anim_index: Some(0),
            q_frame: 4,
        };
        let mut entries = vec![
            VisibleModelEntry {
                skmd_idx: 2,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k0),
                alpha_tested: true,
                uniforms: m(1.0),
            },
            VisibleModelEntry {
                skmd_idx: 1,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k0),
                alpha_tested: false,
                uniforms: m(2.0),
            },
            VisibleModelEntry {
                skmd_idx: 2,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k0),
                alpha_tested: true,
                uniforms: m(3.0),
            },
            VisibleModelEntry {
                skmd_idx: 1,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k0),
                alpha_tested: false,
                uniforms: m(4.0),
            },
            VisibleModelEntry {
                skmd_idx: 1,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k1),
                alpha_tested: false,
                uniforms: m(5.0),
            },
        ];

        let mut uniforms = Vec::new();
        let mut batches = Vec::new();
        pack_instanced_batches(&mut entries, true, &mut uniforms, &mut batches);

        assert_eq!(uniforms.len(), 5);
        assert_eq!(batches.len(), 3);
        assert_eq!(
            batches[0],
            InstancedBatchSpec {
                skmd_idx: 1,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k0),
                start: 0,
                end: 2,
            }
        );
        assert_eq!(
            batches[1],
            InstancedBatchSpec {
                skmd_idx: 1,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k1),
                start: 2,
                end: 3,
            }
        );
        assert_eq!(
            batches[2],
            InstancedBatchSpec {
                skmd_idx: 2,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k0),
                start: 3,
                end: 5,
            }
        );
        let txs: Vec<f32> = uniforms.iter().map(|u| u.model_matrix[3][0]).collect();
        assert_eq!(txs, vec![2.0, 4.0, 5.0, 1.0, 3.0]);
    }

    #[test]
    fn pack_instanced_batches_preserves_translucent_order_and_merges_adjacent() {
        let m = |alpha: f32| {
            let mut u = M3ModelUniforms::from_matrix([
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ]);
            u.tint[3] = alpha;
            u
        };
        let k0 = SkmdPoseKey {
            part_idx: 0,
            anim_index: Some(0),
            q_frame: 0,
        };
        let mut uniforms = vec![m(1.0), m(1.0)];
        let mut entries = vec![
            VisibleModelEntry {
                skmd_idx: 5,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k0),
                alpha_tested: false,
                uniforms: m(0.8),
            },
            VisibleModelEntry {
                skmd_idx: 5,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k0),
                alpha_tested: false,
                uniforms: m(0.6),
            },
            VisibleModelEntry {
                skmd_idx: 3,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k0),
                alpha_tested: false,
                uniforms: m(0.4),
            },
            VisibleModelEntry {
                skmd_idx: 5,
                part_idx: 0,
                pose_ref: PoseBufferRef::Cached(k0),
                alpha_tested: false,
                uniforms: m(0.2),
            },
        ];
        let mut batches = Vec::new();
        pack_instanced_batches(&mut entries, false, &mut uniforms, &mut batches);

        assert_eq!(uniforms.len(), 6);
        assert_eq!(batches.len(), 3);
        assert_eq!(
            (batches[0].skmd_idx, batches[0].start, batches[0].end),
            (5, 2, 4)
        );
        assert_eq!(
            (batches[1].skmd_idx, batches[1].start, batches[1].end),
            (3, 4, 5)
        );
        assert_eq!(
            (batches[2].skmd_idx, batches[2].start, batches[2].end),
            (5, 5, 6)
        );
        let alphas: Vec<f32> = uniforms[2..].iter().map(|u| u.tint[3]).collect();
        assert_eq!(alphas, vec![0.8, 0.6, 0.4, 0.2]);
    }

    #[test]
    fn dynamic_vertex_buffer_packs_slices_grows_and_uploads_once_per_frame() {
        let Ok((device, queue)) = pollster::block_on(headless_device("M3 Dynamic Arena Unit"))
        else {
            return;
        };
        let mut arena = M3DynamicVertexBuffer::new(&device, 64, "Test Dynamic Arena");
        assert!(arena.is_empty());
        assert!(!arena.upload(&device, &queue));
        assert_eq!(arena.upload_count(), 0);

        let v =
            mandrake_view::model::ModelVertex::new([1.0, 2.0, 3.0], [0.0, 1.0, 0.0], [0.5, 0.5]);
        let slice_a = vec![v; 40];
        let slice_b = vec![v; 50];
        let off_a = arena.push_vertices(&slice_a);
        let off_b = arena.push_vertices(&slice_b);
        let stride = std::mem::size_of::<mandrake_view::model::ModelVertex>() as u64;
        assert_eq!(off_a, 0);
        assert_eq!(off_b, 40 * stride);
        assert_eq!(arena.len_verts(), 90);
        assert!(arena.upload(&device, &queue));
        assert_eq!(arena.upload_count(), 1);
        assert!(arena.capacity_verts() >= 90);
        assert!(arena.capacity_verts().is_power_of_two());

        let grown_cap = arena.capacity_verts();
        arena.clear();
        assert!(arena.is_empty());
        assert_eq!(arena.capacity_verts(), grown_cap);
        assert!(!arena.upload(&device, &queue));
        assert_eq!(arena.upload_count(), 1);
    }

    #[test]
    fn pack_instanced_batches_merges_shared_dynamic_arena_slices() {
        let m = |tx: f32| {
            M3ModelUniforms::from_matrix([
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [tx, 0.0, 0.0, 1.0],
            ])
        };
        let mut entries = vec![
            VisibleModelEntry {
                skmd_idx: 3,
                part_idx: 0,
                pose_ref: PoseBufferRef::DynamicArena(720),
                alpha_tested: false,
                uniforms: m(1.0),
            },
            VisibleModelEntry {
                skmd_idx: 3,
                part_idx: 0,
                pose_ref: PoseBufferRef::DynamicArena(0),
                alpha_tested: false,
                uniforms: m(2.0),
            },
            VisibleModelEntry {
                skmd_idx: 3,
                part_idx: 0,
                pose_ref: PoseBufferRef::DynamicArena(720),
                alpha_tested: false,
                uniforms: m(3.0),
            },
        ];
        let mut uniforms = Vec::new();
        let mut batches = Vec::new();
        pack_instanced_batches(&mut entries, true, &mut uniforms, &mut batches);
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].pose_ref, PoseBufferRef::DynamicArena(0));
        assert_eq!(batches[0].start..batches[0].end, 0..1);
        assert_eq!(batches[1].pose_ref, PoseBufferRef::DynamicArena(720));
        assert_eq!(batches[1].start..batches[1].end, 1..3);
    }

    #[test]
    fn frustum_extracts_six_planes_for_zo_perspective_and_sphere_margins() {
        let cam = Camera::new([0.0, 1.0, 10.0], 20.0, 0.0, 0.5);
        let aspect = 16.0 / 9.0;
        let vp = cam.view_proj_matrix(aspect);
        let frustum = Frustum::from_view_proj(vp.to_cols_array_2d());
        let eye = cam.eye_position();
        let target = cam.target;
        let fwd_raw = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
        let fwd_len =
            (fwd_raw[0] * fwd_raw[0] + fwd_raw[1] * fwd_raw[1] + fwd_raw[2] * fwd_raw[2]).sqrt();
        let fwd = [
            fwd_raw[0] / fwd_len,
            fwd_raw[1] / fwd_len,
            fwd_raw[2] / fwd_len,
        ];
        let right = [fwd[2], 0.0, -fwd[0]];
        let r_len = (right[0] * right[0] + right[2] * right[2]).sqrt();
        let right = [right[0] / r_len, 0.0, right[2] / r_len];
        let up = [
            right[1] * fwd[2] - right[2] * fwd[1],
            right[2] * fwd[0] - right[0] * fwd[2],
            right[0] * fwd[1] - right[1] * fwd[0],
        ];

        assert!(frustum.intersects_sphere(target, 0.0));

        let behind_eye = [
            eye[0] - fwd[0] * 5.0,
            eye[1] - fwd[1] * 5.0,
            eye[2] - fwd[2] * 5.0,
        ];
        assert!(!frustum.intersects_sphere(behind_eye, 0.1));
        assert!(frustum.intersects_sphere(behind_eye, 6.0));
        let before_near = [
            eye[0] + fwd[0] * (cam.near * 0.25),
            eye[1] + fwd[1] * (cam.near * 0.25),
            eye[2] + fwd[2] * (cam.near * 0.25),
        ];
        assert!(!frustum.intersects_sphere(before_near, 0.05));
        let past_near = [
            eye[0] + fwd[0] * (cam.near + 0.5),
            eye[1] + fwd[1] * (cam.near + 0.5),
            eye[2] + fwd[2] * (cam.near + 0.5),
        ];
        assert!(frustum.intersects_sphere(past_near, 0.0));

        let beyond_far = [
            eye[0] + fwd[0] * (cam.far + 10.0),
            eye[1] + fwd[1] * (cam.far + 10.0),
            eye[2] + fwd[2] * (cam.far + 10.0),
        ];
        assert!(!frustum.intersects_sphere(beyond_far, 1.0));
        assert!(frustum.intersects_sphere(beyond_far, 12.0));
        let inside_far = [
            eye[0] + fwd[0] * (cam.far - 5.0),
            eye[1] + fwd[1] * (cam.far - 5.0),
            eye[2] + fwd[2] * (cam.far - 5.0),
        ];
        assert!(frustum.intersects_sphere(inside_far, 0.0));

        let half_h = cam.distance * (cam.fov_y * 0.5).tan();
        let half_w = half_h * aspect;
        let offset = |dir: [f32; 3], dist: f32| {
            [
                target[0] + dir[0] * dist,
                target[1] + dir[1] * dist,
                target[2] + dir[2] * dist,
            ]
        };
        assert!(frustum.intersects_sphere(offset(right, half_w - 0.5), 0.0));
        assert!(!frustum.intersects_sphere(offset(right, half_w + 2.0), 0.5));
        assert!(frustum.intersects_sphere(offset(right, half_w + 2.0), 2.5));

        assert!(frustum.intersects_sphere(offset(right, -(half_w - 0.5)), 0.0));
        assert!(!frustum.intersects_sphere(offset(right, -(half_w + 2.0)), 0.5));
        assert!(frustum.intersects_sphere(offset(right, -(half_w + 2.0)), 2.5));

        assert!(frustum.intersects_sphere(offset(up, half_h - 0.5), 0.0));
        assert!(!frustum.intersects_sphere(offset(up, half_h + 2.0), 0.5));
        assert!(frustum.intersects_sphere(offset(up, half_h + 2.0), 2.5));

        assert!(frustum.intersects_sphere(offset(up, -(half_h - 0.5)), 0.0));
        assert!(!frustum.intersects_sphere(offset(up, -(half_h + 2.0)), 0.5));
        assert!(frustum.intersects_sphere(offset(up, -(half_h + 2.0)), 2.5));
    }

    #[test]
    fn shadow_frustum_culls_ortho_box_and_keeps_offscreen_casters() {
        let light = mandrake_view::m3::M3GlobalLight::default();
        let target = [4.0, 1.0, -6.0];
        let extent = 20.0;
        let su = M3ShadowMapUniforms::from_light_and_target(&light, target, extent);
        let shadow_frustum = Frustum::from_view_proj(su.light_view_proj);

        assert!(shadow_frustum.intersects_sphere(target, 0.0));
        assert!(shadow_frustum.intersects_sphere([target[0] + 15.0, target[1], target[2]], 1.0));
        assert!(!shadow_frustum.intersects_sphere([target[0] + 55.0, target[1], target[2]], 1.0));
        assert!(!shadow_frustum.intersects_sphere([target[0], target[1], target[2] - 55.0], 1.0));

        let close_cam = Camera::new(target, 12.0, 0.0, 0.7);
        let cam_frustum =
            Frustum::from_view_proj(close_cam.view_proj_matrix(16.0 / 9.0).to_cols_array_2d());
        let offscreen_tree = [target[0] + 16.0, target[1] + 4.0, target[2]];
        assert!(!cam_frustum.intersects_sphere(offscreen_tree, 1.0));
        assert!(shadow_frustum.intersects_sphere(offscreen_tree, 1.0));
    }

    #[test]
    fn projectile_casts_shadow_skips_tiny_resting_debris_and_keeps_flying_or_large() {
        let mut p = M3ProjectileSnapshot {
            object_index: 1,
            object_generation: 0,
            skelmodel_id: 0,
            x: 0,
            y: 0,
            z: 0,
            vx: 0,
            vy: 0,
            vz: 0,
            facing: 0,
            pitch: 0,
            roll: 0,
            proj_tag: FourCC(*b"arar"),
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

        assert!(!projectile_casts_shadow(&p, 0.001, 1.0));
        assert!(!projectile_casts_shadow(&p, 0.45, 1.0));
        assert!(projectile_casts_shadow(&p, 1.05, 1.0));
        assert!(!projectile_casts_shadow(&p, 1.05, 0.5));

        p.vx = 20;
        assert!(projectile_casts_shadow(&p, 0.45, 1.0));
        assert!(!projectile_casts_shadow(&p, 0.001, 1.0));
    }

    #[test]
    fn attached_child_world_matrices_separates_mesh_rel_scale_from_lpgr_bone_scale() {
        let root_world = mandrake_view::m3::m3_model_matrix([10.0, 2.0, -5.0], 0, 1.0);
        let hand_bone_zup = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.2, 0.3, 0.5, 1.0],
        ];
        let wacs_bone_zup = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [-0.369_004, 0.0, -0.738_008, 1.0],
        ];

        let (child_mesh_world, child_lpgr_world) =
            attached_child_world_matrices(root_world, root_world, hand_bone_zup, 1.3, 0.001);
        let mesh_col0_len = (child_mesh_world[0][0].powi(2)
            + child_mesh_world[0][1].powi(2)
            + child_mesh_world[0][2].powi(2))
        .sqrt();
        assert!(
            (mesh_col0_len - 1300.0).abs() < 1e-2,
            "mesh transform keeps parent_scale/child_scale = 1300.0, got {mesh_col0_len}"
        );

        let lpgr_world = m3_mat4_mul(
            child_lpgr_world,
            m3_bone_matrix_yup(wacs_bone_zup, 0.001, 1.0),
        );
        let hand_world = m3_mat4_mul(root_world, m3_bone_matrix_yup(hand_bone_zup, 1.3, 1.0));
        let offset = ((lpgr_world[3][0] - hand_world[3][0]).powi(2)
            + (lpgr_world[3][1] - hand_world[3][1]).powi(2)
            + (lpgr_world[3][2] - hand_world[3][2]).powi(2))
        .sqrt();
        let expected_offset = (0.369_004_f32.powi(2) + 0.738_008_f32.powi(2)).sqrt() * 0.001;
        assert!(
            (offset - expected_offset).abs() < 1e-5,
            "LPGR offset must use child part.scale ({expected_offset:.6}), got {offset:.6}"
        );

        let (grandchild_mesh_world, grandchild_lpgr_world) = attached_child_world_matrices(
            child_mesh_world,
            child_lpgr_world,
            wacs_bone_zup,
            0.001,
            0.5,
        );
        let gc_mesh_col0 = (grandchild_mesh_world[0][0].powi(2)
            + grandchild_mesh_world[0][1].powi(2)
            + grandchild_mesh_world[0][2].powi(2))
        .sqrt();
        assert!(
            (gc_mesh_col0 - (1.3 / 0.5)).abs() < 1e-4,
            "2-level attached mesh inherits root part_scale / grandchild_scale (2.6), got {gc_mesh_col0}"
        );
        let gc_lpgr_col0 = (grandchild_lpgr_world[0][0].powi(2)
            + grandchild_lpgr_world[0][1].powi(2)
            + grandchild_lpgr_world[0][2].powi(2))
        .sqrt();
        assert!(
            (gc_lpgr_col0 - 1.0).abs() < 1e-5,
            "2-level attached LPGR basis stays unscaled (1.0), got {gc_lpgr_col0}"
        );
    }
}
