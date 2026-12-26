use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_m3_render::{
    M3BoneEffectTag, M3LocalBounds, M3ModelRenderer, M3StaticSkmd, TxstBindGroupCache,
    load_static_skmd_cached, tag_data,
};
use mandrake_render::PointLight;
use mandrake_tag::m3::{
    LoliTag, M3_MARKER_TYPE_PROJECTILE, M3MeshTag, M3MonsterVisuals, M3ProjectileTag, M3SceneryTag,
    M3UnitTag,
};
use mandrake_tag::mesh::MarkerPaletteEntry;
use mandrake_tag::{ObjectDefinition, TagArchive};
use mandrake_view::m3::{
    M3LocalLightParams, m3_bone_matrix_yup, m3_mat4_mul, m3_model_matrix_angles,
};

use super::{
    BALLISTIC_SKMD_LPGR, BALLISTIC_SKMD_OBSERVER, BALLISTIC_SKMD_PROJECTILE, BALLISTIC_SKMD_SOUND,
    MARKER_FLAG_INVISIBLE, SCENERY_FLAG_RANDOM_FACING, resolve_helper_skmd_id,
};

#[derive(Clone, Copy, Debug)]
pub(super) enum MarkerRollSource {
    Zero,
    SceneryTypeData,
    MarkerRoll,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PlacedAttachment {
    pub(super) skmd_idx: usize,
    pub(super) part_idx: usize,
    pub(super) local_bone_yup: [[f32; 4]; 4],
    pub(super) world_matrix: [[f32; 4]; 4],
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PlacedLightAttachment {
    pub(super) loli_id: FourCC,
    pub(super) local_pos: [f32; 3],
    pub(super) params: Option<(f32, [f32; 4])>,
}

#[derive(Clone, Debug)]
pub(super) struct PlacedEditorMarker {
    pub(super) marker_type: i16,
    pub(super) difficulty_flags: i16,
    pub(super) invisible: bool,
    pub(super) world_pos: [f32; 3],
    pub(super) model_matrix: [[f32; 4]; 4],
    pub(super) obj_scale: f32,
    pub(super) uses_pitch: bool,
    pub(super) roll_source: MarkerRollSource,
    pub(super) skmd_idx: Option<usize>,
    pub(super) part_idx: usize,
    pub(super) is_helper_model: bool,
    pub(super) local_bounds: Option<M3LocalBounds>,
    pub(super) attachments: Vec<PlacedAttachment>,
    pub(super) light_attachments: Vec<PlacedLightAttachment>,
}

type SkmdCacheKey = (FourCC, Option<[u8; 3]>, Option<[u8; 3]>);

fn object_scale_for(archive: &TagArchive, object_tag: Option<FourCC>) -> f32 {
    let Some(id) = object_tag else {
        return 1.0;
    };
    let Some(raw) = tag_data(archive, b"obje", id) else {
        return 1.0;
    };
    let Ok(obje) = ObjectDefinition::from_bytes(id, &raw) else {
        return 1.0;
    };
    if obje.scale == 0 {
        1.0
    } else {
        f32::from(obje.scale) / 256.0
    }
}

fn transform_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

fn attached_child_local_matrix(
    bone_zup: [[f32; 4]; 4],
    parent_scale: f32,
    child_scale: f32,
) -> [[f32; 4]; 4] {
    let rel_scale = if child_scale > 1e-6 {
        parent_scale / child_scale
    } else {
        parent_scale
    };
    m3_bone_matrix_yup(bone_zup, parent_scale, rel_scale)
}

pub(super) fn marker_world_transform(
    marker: &mandrake_tag::mesh::MarkerEntry,
    half_w: f32,
    half_d: f32,
    obj_scale: f32,
    uses_pitch: bool,
    roll_source: MarkerRollSource,
) -> ([f32; 3], [[f32; 4]; 4]) {
    let col = marker.x as f32 / 512.0;
    let row = marker.y as f32 / 512.0;
    let world_pos = [half_w - col, marker.z as f32 / 512.0, row - half_d];
    let pitch = if uses_pitch { marker.pitch } else { 0 };
    let roll = match roll_source {
        MarkerRollSource::Zero => 0,
        MarkerRollSource::SceneryTypeData => {
            i16::from_be_bytes([marker.type_data[0x14], marker.type_data[0x15]])
        }
        MarkerRollSource::MarkerRoll => marker.roll,
    };
    let model_matrix = m3_model_matrix_angles(world_pos, marker.yaw as u16, pitch, roll, obj_scale);
    (world_pos, model_matrix)
}

pub(super) fn collect_local_lights_from_markers(
    placed_markers: &[PlacedEditorMarker],
) -> Vec<PointLight> {
    let mut lights = Vec::new();
    for marker in placed_markers {
        if marker.invisible {
            continue;
        }
        for att in &marker.light_attachments {
            if let Some((radius_cells, color)) = att.params {
                let pos = transform_point(&marker.model_matrix, att.local_pos);
                lights.push(PointLight {
                    pos: [pos[0], pos[1], pos[2], radius_cells],
                    color,
                });
            }
        }
    }
    lights
}

struct SkmdCacheLoader<'a> {
    archive: &'a TagArchive,
    ballistic_helper: Option<&'a TagArchive>,
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    renderer: &'a M3ModelRenderer,
    txst_cache: TxstBindGroupCache,
    helper_txst_cache: TxstBindGroupCache,
    indices: HashMap<(bool, SkmdCacheKey), Option<usize>>,
    cache: Vec<M3StaticSkmd>,
}

impl<'a> SkmdCacheLoader<'a> {
    fn new(
        archive: &'a TagArchive,
        ballistic_helper: Option<&'a TagArchive>,
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        renderer: &'a M3ModelRenderer,
    ) -> Self {
        Self {
            archive,
            ballistic_helper,
            device,
            queue,
            renderer,
            txst_cache: TxstBindGroupCache::default(),
            helper_txst_cache: TxstBindGroupCache::default(),
            indices: HashMap::new(),
            cache: Vec::new(),
        }
    }

    fn load_or_get(
        &mut self,
        use_helper: bool,
        skmd_id: FourCC,
        preferred_state: &str,
        primary: Option<[u8; 3]>,
        secondary: Option<[u8; 3]>,
    ) -> Option<usize> {
        let src_archive = if use_helper {
            self.ballistic_helper?
        } else {
            self.archive
        };
        let cache_ref = if use_helper {
            &mut self.helper_txst_cache
        } else {
            &mut self.txst_cache
        };
        let (p_col, s_col) = cache_ref.canonical_colors(src_archive, skmd_id, primary, secondary);
        let key = (use_helper, (skmd_id, p_col, s_col));
        if let Some(&existing) = self.indices.get(&key) {
            return existing;
        }
        let loaded = load_static_skmd_cached(
            src_archive,
            skmd_id,
            preferred_state,
            p_col,
            s_col,
            self.device,
            self.queue,
            self.renderer,
            cache_ref,
        );
        let idx = loaded.map(|model| {
            let i = self.cache.len();
            self.cache.push(model);
            i
        });
        self.indices.insert(key, idx);
        idx
    }
}

#[allow(clippy::type_complexity)]
pub(super) fn collect_editor_markers(
    archive: &TagArchive,
    ballistic_helper: Option<&TagArchive>,
    mesh: &M3MeshTag,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &M3ModelRenderer,
) -> (
    Vec<M3StaticSkmd>,
    Vec<PlacedEditorMarker>,
    Vec<PointLight>,
    usize,
    usize,
    usize,
    bool,
) {
    let mut loader = SkmdCacheLoader::new(archive, ballistic_helper, device, queue, renderer);
    let mut placed = Vec::with_capacity(mesh.mesh.markers.len());
    let mut lights = Vec::new();
    let mut unit_markers = 0usize;
    let mut scenery_markers = 0usize;
    let mut other_markers = 0usize;

    let mut scen_info: HashMap<FourCC, Option<(FourCC, f32, i16, bool)>> = HashMap::new();
    let mut unit_info: HashMap<FourCC, Option<(FourCC, f32, Option<[u8; 3]>, Option<[u8; 3]>)>> =
        HashMap::new();
    let mut proj_info: HashMap<FourCC, Option<(FourCC, f32)>> = HashMap::new();
    let mut loli_info: HashMap<FourCC, Option<(f32, [f32; 4])>> = HashMap::new();

    let mut helper_models_loaded = false;
    let mut helper_skmd_idx: HashMap<FourCC, Option<usize>> = HashMap::new();
    if ballistic_helper.is_some() {
        for id in [
            BALLISTIC_SKMD_SOUND,
            BALLISTIC_SKMD_OBSERVER,
            BALLISTIC_SKMD_PROJECTILE,
            BALLISTIC_SKMD_LPGR,
        ] {
            let loaded = loader.load_or_get(true, id, "", None, None);
            if loaded.is_some() {
                helper_models_loaded = true;
            }
            helper_skmd_idx.insert(id, loaded);
        }
    }

    let half_w = f32::from(mesh.mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.mesh.cell_height) * 0.5;

    for (marker_idx, marker) in mesh.mesh.markers.iter().enumerate() {
        let invisible = (marker.flags & MARKER_FLAG_INVISIBLE) != 0;
        let pal = mesh
            .mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == marker.marker_type)
            .nth(marker.palette_index as usize);

        let mut skmd_idx = None;
        let mut part_idx = 0usize;
        let mut obj_scale = 1.0f32;
        let mut uses_pitch = false;
        let mut roll_source = MarkerRollSource::Zero;
        let mut primary_color = None;
        let mut secondary_color = None;
        let mut is_helper_model = false;

        match marker.marker_type {
            MarkerPaletteEntry::TYPE_SCENERY => {
                scenery_markers += 1;
                if let Some(pal) = pal {
                    let info = *scen_info.entry(pal.tag_id).or_insert_with(|| {
                        let raw = tag_data(archive, b"scen", pal.tag_id)?;
                        let scen = M3SceneryTag::from_bytes(&raw).ok()?;
                        let id = scen.intact_skmd?;
                        let scale = object_scale_for(archive, scen.object_tag);
                        let rand_f = (scen.flags & SCENERY_FLAG_RANDOM_FACING) != 0;
                        Some((id, scale, scen.sequence_index, rand_f))
                    });
                    if let Some((id, scale, seq_idx, rand_f)) = info {
                        obj_scale = scale;
                        uses_pitch = !rand_f;
                        roll_source = MarkerRollSource::SceneryTypeData;
                        if let Some(idx) = loader.load_or_get(false, id, "", None, None) {
                            part_idx = loader.cache[idx].pick_part_index(seq_idx, marker_idx);
                            skmd_idx = Some(idx);
                        }
                    }
                }
            }
            MarkerPaletteEntry::TYPE_UNIT => {
                unit_markers += 1;
                if let Some(pal) = pal {
                    let info = *unit_info.entry(pal.tag_id).or_insert_with(|| {
                        let u_raw = tag_data(archive, b"unit", pal.tag_id)?;
                        let unit = M3UnitTag::from_bytes(&u_raw).ok()?;
                        let m_raw = tag_data(archive, b"mons", unit.monster_tag)?;
                        let mons = M3MonsterVisuals::from_bytes(&m_raw).ok()?;
                        let id = mons.skmd_tag?;
                        let scale = object_scale_for(archive, mons.object_tag);
                        Some((id, scale, unit.primary_color, unit.secondary_color))
                    });
                    if let Some((id, scale, pcol, scol)) = info {
                        obj_scale = scale;
                        primary_color = pcol;
                        secondary_color = scol;
                        if let Some(idx) = loader.load_or_get(false, id, "idle", pcol, scol) {
                            part_idx = loader.cache[idx].pick_part_index(-1, marker_idx);
                            skmd_idx = Some(idx);
                        }
                    }
                }
            }
            M3_MARKER_TYPE_PROJECTILE => {
                other_markers += 1;
                if let Some(pal) = pal {
                    let info = *proj_info.entry(pal.tag_id).or_insert_with(|| {
                        let raw = tag_data(archive, b"proj", pal.tag_id)?;
                        let proj = M3ProjectileTag::from_bytes(pal.tag_id, &raw).ok()?;
                        let id = proj.skmd_tag?;
                        let scale = object_scale_for(archive, proj.object_tag);
                        Some((id, scale))
                    });
                    if let Some((id, scale)) = info {
                        obj_scale = scale;
                        uses_pitch = true;
                        roll_source = MarkerRollSource::MarkerRoll;
                        if let Some(idx) = loader.load_or_get(false, id, "", None, None) {
                            part_idx = loader.cache[idx].pick_part_index(-1, marker_idx);
                            skmd_idx = Some(idx);
                        }
                    }
                }
                if skmd_idx.is_none()
                    && let Some(Some(idx)) = helper_skmd_idx.get(&BALLISTIC_SKMD_PROJECTILE)
                {
                    skmd_idx = Some(*idx);
                    is_helper_model = true;
                }
            }
            other => {
                other_markers += 1;
                if let Some(helper_id) = resolve_helper_skmd_id(other)
                    && let Some(Some(idx)) = helper_skmd_idx.get(&helper_id)
                {
                    skmd_idx = Some(*idx);
                    is_helper_model = true;
                }
            }
        }

        let (world_pos, model_matrix) =
            marker_world_transform(marker, half_w, half_d, obj_scale, uses_pitch, roll_source);

        let mut local_bounds = None;
        let mut attachments = Vec::new();
        let mut light_attachments = Vec::new();
        if let Some(idx) = skmd_idx {
            local_bounds = loader.cache[idx].part_bounds(part_idx);

            let att_effects = loader.cache[idx].attachments.clone();
            for att in att_effects {
                if let M3BoneEffectTag::Loli(loli_id) = att.tag {
                    let params = *loli_info.entry(loli_id).or_insert_with(|| {
                        let loli_raw = tag_data(archive, b"loli", loli_id)?;
                        let loli = LoliTag::from_bytes(&loli_raw).ok()?;
                        let lp = M3LocalLightParams::from_loli(&loli);
                        Some((
                            lp.radius_cells,
                            [lp.color[0], lp.color[1], lp.color[2], lp.intensity],
                        ))
                    });
                    light_attachments.push(PlacedLightAttachment {
                        loli_id,
                        local_pos: att.local_pos,
                        params,
                    });
                    if !invisible && let Some((radius_cells, color)) = params {
                        let pos = transform_point(&model_matrix, att.local_pos);
                        lights.push(PointLight {
                            pos: [pos[0], pos[1], pos[2], radius_cells],
                            color,
                        });
                    }
                }
            }

            if !is_helper_model && let Some(part) = loader.cache[idx].parts.get(part_idx) {
                let parent_scale = part.scale;
                let bone_children: Vec<(FourCC, [[f32; 4]; 4])> = part
                    .skmd_attachments
                    .iter()
                    .zip(part.attach_bones.iter())
                    .map(|(&(_, cid), &bm)| (cid, bm))
                    .collect();
                for (child_id, bone_mat) in bone_children {
                    if let Some(child_idx) =
                        loader.load_or_get(false, child_id, "", primary_color, secondary_color)
                        && let Some(child_part) = loader.cache[child_idx].parts.first()
                    {
                        let local_bone_yup =
                            attached_child_local_matrix(bone_mat, parent_scale, child_part.scale);
                        let world_matrix = m3_mat4_mul(model_matrix, local_bone_yup);
                        attachments.push(PlacedAttachment {
                            skmd_idx: child_idx,
                            part_idx: 0,
                            local_bone_yup,
                            world_matrix,
                        });
                    }
                }
            }
        }

        placed.push(PlacedEditorMarker {
            marker_type: marker.marker_type,
            difficulty_flags: marker.difficulty_flags,
            invisible,
            world_pos,
            model_matrix,
            obj_scale,
            uses_pitch,
            roll_source,
            skmd_idx,
            part_idx,
            is_helper_model,
            local_bounds,
            attachments,
            light_attachments,
        });
    }

    (
        loader.cache,
        placed,
        lights,
        unit_markers,
        scenery_markers,
        other_markers,
        helper_models_loaded,
    )
}
