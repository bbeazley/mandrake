use std::collections::HashMap;

use mandrake_common::FourCC;
#[cfg(all(test, feature = "slow-tests"))]
use mandrake_m3_render::LPGR_FLAG_USE_OWNER_COLOR;
use mandrake_m3_render::lpgr::{LPGR_FLAG_HAS_DURATION, LPGR_FLAG_HAS_LIFESPAN};
use mandrake_m3_render::{
    LPGR_FLAG_DECREMENT_TARGET_ON_DEATH, LocalRng, LpgrDef, LpgrGroup,
    M3_BILLBOARD_FLAG_PREMULT_ADDITIVE, PhysDef, SpriDef,
};
#[cfg(test)]
use mandrake_m3_render::{LPGR_FLAG_DIES_BELOW_SURFACE, LPGR_FLAG_DIES_WHEN_EMPTY};
use mandrake_m3_sim::M3SimSnapshot;
use mandrake_render::{
    BillboardRenderer, RenderPipelineConfig, TextureAtlas, create_atlas_from_images_with_offsets,
};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{LoliTag, TxstTag};
use mandrake_view::billboard::BillboardInstance;

use super::enhanced_fire::{EnhancedFireSink, GroundFireMotionState, collect_lpgr_enhanced_fire};
use super::map::tag_data;
use super::skmd::{BoneEffectTag, m3_fixed_f32_to_world};
use super::textures::decode_txst_m3_spri_rgba_at;

mod dynamic;
mod grsp;
mod markers;
mod projectiles;
#[cfg(test)]
#[path = "effects_tests.rs"]
mod tests;
mod weather;

pub(super) use dynamic::*;
pub(super) use grsp::*;
pub(super) use markers::*;
pub(super) use projectiles::*;
pub(super) use weather::*;

pub(super) const M3_GROUND_MARKER_LIFETIME_TICKS: u32 = 20;
pub(super) const M3_MAX_GROUND_MARKERS: usize = 256;

pub(super) const M3_BILLBOARD_FLAG_CYLINDRICAL: u32 = 8;

#[derive(Clone, Copy)]
pub(super) struct LpgrEmitterDesc {
    pub(super) sprite_tag: FourCC,
    pub(super) def: LpgrDef,
    pub(super) phys: Option<PhysDef>,
    #[cfg(all(test, feature = "slow-tests"))]
    pub(super) initial_radius: f32,
    #[cfg(all(test, feature = "slow-tests"))]
    pub(super) use_owner_color: bool,
    #[cfg(all(test, feature = "slow-tests"))]
    pub(super) is_gas: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LpgrChainLight {
    pub(super) sprite_idx: Option<usize>,
    pub(super) loli_tag: FourCC,
    pub(super) z_offset: f32,
    pub(super) lifespan_ticks: i32,
}

#[derive(Clone)]
pub(super) struct LpgrChainInfo {
    pub(super) sprites: Vec<LpgrEmitterDesc>,
    pub(super) lights: Vec<LpgrChainLight>,
    pub(super) z_offset: f32,
    #[cfg(test)]
    pub(super) dies_below_surface: bool,
    #[cfg(test)]
    pub(super) dies_when_empty: bool,
}

pub(super) fn camera_basis_from_eye_target(
    eye: [f32; 3],
    target: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let to_cam = [eye[0] - target[0], eye[1] - target[1], eye[2] - target[2]];
    let len = (to_cam[0] * to_cam[0] + to_cam[1] * to_cam[1] + to_cam[2] * to_cam[2]).sqrt();
    let dir = if len > 1e-4 {
        [to_cam[0] / len, to_cam[1] / len, to_cam[2] / len]
    } else {
        [0.0, 0.0, 1.0]
    };
    let rx = dir[2];
    let rz = -dir[0];
    let rlen = (rx * rx + rz * rz).sqrt();
    let cam_right = if rlen > 1e-4 {
        [rx / rlen, 0.0, rz / rlen]
    } else {
        [1.0, 0.0, 0.0]
    };
    let cam_up = [
        dir[1] * cam_right[2] - dir[2] * cam_right[1],
        dir[2] * cam_right[0] - dir[0] * cam_right[2],
        dir[0] * cam_right[1] - dir[1] * cam_right[0],
    ];
    (cam_right, cam_up)
}

pub(super) fn sort_billboards_back_to_front(
    instances: &mut [BillboardInstance],
    camera_eye: [f32; 3],
) {
    if instances.len() <= 1 {
        return;
    }
    instances.sort_by(|a, b| {
        let da = (a.position[0] - camera_eye[0]).powi(2)
            + (a.position[1] - camera_eye[1]).powi(2)
            + (a.position[2] - camera_eye[2]).powi(2);
        let db = (b.position[0] - camera_eye[0]).powi(2)
            + (b.position[1] - camera_eye[1]).powi(2)
            + (b.position[2] - camera_eye[2]).powi(2);
        db.total_cmp(&da)
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum DynamicEffectOwner {
    Placed(usize),
    Scenery(usize),
    Monster(i16),
    Projectile(usize),
    SkelModel(u64),
    VisualProp(u64),
}

pub(super) type DynamicLpgrKey = (DynamicEffectOwner, FourCC, usize, usize);

#[derive(Clone, Copy)]
pub(super) struct DynamicBoneEffect {
    pub(super) owner: DynamicEffectOwner,
    pub(super) slot: usize,
    pub(super) render_world_pos: [f32; 3],
    pub(super) sim_world_pos: [f32; 3],
    pub(super) spawn_prev_world_pos: Option<[f32; 3]>,
    pub(super) world_vel: Option<[f32; 3]>,
    pub(super) tag: BoneEffectTag,
    pub(super) phase: f32,
    pub(super) owner_color: Option<[u8; 3]>,
}

pub(super) struct CachedSpri {
    pub(super) def: SpriDef,
    pub(super) layer_frames: Vec<Option<usize>>,
}

pub(super) fn load_spri_into_atlas(
    archive: &TagArchive,
    spri_id: FourCC,
    images: &mut Vec<image::RgbaImage>,
    offsets: &mut Vec<(i16, i16)>,
) -> Option<CachedSpri> {
    load_spri_into_atlas_at(archive, spri_id, 0, images, offsets)
}

fn load_spri_into_atlas_at(
    archive: &TagArchive,
    spri_id: FourCC,
    base_index: usize,
    images: &mut Vec<image::RgbaImage>,
    offsets: &mut Vec<(i16, i16)>,
) -> Option<CachedSpri> {
    let spri_raw = tag_data(archive, b"spri", spri_id)?;
    let def = SpriDef::from_bytes(&spri_raw)?;
    if def.layers.is_empty() || def.anims.is_empty() {
        return None;
    }
    let mut layer_frames = Vec::with_capacity(def.layers.len());
    let mut any_loaded = false;
    for layer in &def.layers {
        let frame_idx = layer.texture_stack.and_then(|txst_bytes| {
            let txst_id = FourCC::new(txst_bytes);
            let (w, h, rgba) = decode_txst_m3_spri_rgba_at(
                archive,
                txst_id,
                layer.stack_index as usize,
                layer.texture_index as usize,
            )?;
            let img = image::RgbaImage::from_raw(w, h, rgba)?;
            let idx = base_index + images.len();
            images.push(img);
            offsets.push(((w / 2) as i16, (h / 2) as i16));
            any_loaded = true;
            Some(idx)
        });
        layer_frames.push(frame_idx);
    }
    if !any_loaded {
        return None;
    }
    Some(CachedSpri { def, layer_frames })
}

pub(super) fn lpgr_prewarm_ticks(def: &LpgrDef) -> u32 {
    if (def.flags & LPGR_FLAG_DECREMENT_TARGET_ON_DEATH) != 0 {
        return 0;
    }
    let target = i32::from(def.target_count_base).max(1);
    let fade = i32::from(def.fade_in_base).max(0);
    target.max(fade).clamp(1, 30) as u32
}

pub(super) fn lpgr_seed_from_phase(phase: f32, salt: u32) -> u32 {
    let bits = phase.to_bits();
    bits.wrapping_mul(0x9e37_79b9) ^ salt.wrapping_mul(0x85eb_ca6b) ^ 0x1335_0001
}

pub(super) fn lpgr_world_to_fixed(mesh: &mandrake_tag::mesh::MeshTag, pos: [f32; 3]) -> [i32; 3] {
    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;
    let x = ((half_w - pos[0]) * 512.0).round() as i32;
    let y = ((pos[2] + half_d) * 512.0).round() as i32;
    let z = (pos[1] * 512.0).round() as i32;
    [x, y, z]
}

pub(super) fn surface_z_fixed(mesh: &mandrake_tag::mesh::MeshTag, fx: i32, fy: i32) -> i32 {
    mandrake_m3_sim::physics::get_mesh_height(
        mesh,
        fx,
        fy,
        mandrake_m3_sim::physics::MeshHeightMode::Surface,
    )
}

pub(super) struct DynamicBillboardBuffer {
    gpu: mandrake_render::GrowableGpuBuffer<BillboardInstance>,
    pub(super) count: u32,
}

impl Default for DynamicBillboardBuffer {
    fn default() -> Self {
        Self {
            gpu: mandrake_render::GrowableGpuBuffer::new(
                wgpu::BufferUsages::VERTEX,
                64,
                "M3 Dynamic Billboard Instance Buffer",
            ),
            count: 0,
        }
    }
}

impl DynamicBillboardBuffer {
    pub(super) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: &[BillboardInstance],
    ) {
        self.gpu.upload(device, queue, instances);
        self.count = self.gpu.len();
    }

    pub(super) fn clear(&mut self) {
        self.gpu.clear();
        self.count = 0;
    }

    pub(super) fn as_slice(&self) -> Option<(&wgpu::Buffer, u32)> {
        (self.count > 0)
            .then_some(self.gpu.buffer())
            .flatten()
            .map(|b| (b, self.count))
    }
}

pub(super) struct M3StaticLpgr {
    pub(super) world_pos: [f32; 3],
    pub(super) sprite_tag: FourCC,
    pub(super) group: LpgrGroup,
    pub(super) initial_group: LpgrGroup,
}

pub(super) struct M3EffectSystem {
    pub(super) atlas: TextureAtlas,
    pub(super) spri_cache: HashMap<FourCC, CachedSpri>,
    pub(super) groups: Vec<M3StaticLpgr>,
    pub(super) last_tick: Option<u32>,
    pub(super) instances_buf: DynamicBillboardBuffer,
    pub(super) scratch_instances: Vec<BillboardInstance>,
}

impl M3EffectSystem {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn update_with_fire(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &mut BillboardRenderer,
        mesh: &mandrake_tag::mesh::MeshTag,
        sim_tick: u32,
        render_alpha: f32,
        camera_target: [f32; 3],
        cull_radius_sq: f32,
        mut enhanced_fire: Option<EnhancedFireSink<'_>>,
    ) {
        if self.groups.is_empty() {
            self.instances_buf.clear();
            return;
        }
        let dt = match self.last_tick {
            None => 0,
            Some(prev) if sim_tick < prev => {
                for g in &mut self.groups {
                    g.group = g.initial_group.clone();
                }
                0
            }
            Some(prev) => (sim_tick - prev).min(15),
        };
        self.last_tick = Some(sim_tick);

        self.scratch_instances.clear();
        for (entry_idx, entry) in self.groups.iter_mut().enumerate() {
            let dx = entry.world_pos[0] - camera_target[0];
            let dz = entry.world_pos[2] - camera_target[2];
            if dx * dx + dz * dz > cull_radius_sq {
                continue;
            }
            let Some(spri) = self.spri_cache.get(&entry.sprite_tag) else {
                continue;
            };
            for _ in 0..dt {
                entry
                    .group
                    .step_tick(Some(&spri.def), |fx, fy| surface_z_fixed(mesh, fx, fy));
            }
            if let Some(sink) = enhanced_fire.as_mut()
                && collect_lpgr_enhanced_fire(
                    entry.sprite_tag,
                    &entry.group,
                    Some(&spri.def),
                    mesh,
                    render_alpha,
                    sink.t_sec,
                    (entry_idx as u32).wrapping_mul(2654435761) ^ 0x51a7_0001,
                    GroundFireMotionState::Static,
                    None,
                    sink.ground_cards,
                    sink.volumes,
                    sink.sparks,
                )
            {
                continue;
            }
            entry.group.emit_billboards(
                &spri.def,
                |layer_idx| {
                    let frame_idx = spri.layer_frames.get(layer_idx).copied().flatten()?;
                    self.atlas.frames.get(frame_idx)
                },
                |fx, fy, fz| m3_fixed_f32_to_world(mesh, fx, fy, fz),
                render_alpha,
                &mut self.scratch_instances,
            );
        }
        let _ = billboard_renderer;
        self.instances_buf
            .upload(device, queue, &self.scratch_instances);
    }
}

pub(super) fn mons_ambient_lpgr_tag(archive: &TagArchive, mons_tag: FourCC) -> Option<FourCC> {
    let raw = tag_data(archive, b"mons", mons_tag)?;
    if raw.len() < 0x20c {
        return None;
    }
    let bytes = [raw[0x208], raw[0x209], raw[0x20a], raw[0x20b]];
    if bytes == [0, 0, 0, 0] || bytes == [0xff, 0xff, 0xff, 0xff] {
        return None;
    }
    let id = FourCC::new(bytes);
    archive
        .find_tag_by_id(FourCC::new(*b"lpgr"), id)
        .map(|_| id)
}

pub(super) fn walk_lpgr_chain(archive: &TagArchive, start: FourCC) -> LpgrChainInfo {
    let mut sprites = Vec::new();
    let mut lights = Vec::new();
    let mut z_offset = 0.0f32;
    #[cfg(test)]
    let mut dies_below_surface = false;
    #[cfg(test)]
    let mut dies_when_empty = false;
    let mut cur = Some(start);
    let mut visited = 0usize;
    while let Some(id) = cur {
        if visited >= 8 {
            break;
        }
        visited += 1;
        let Some(raw) = tag_data(archive, b"lpgr", id) else {
            break;
        };
        let Some(def) = LpgrDef::from_bytes(&raw) else {
            break;
        };
        let node_z_offset = f32::from(def.z_offset) / 512.0;
        if visited == 1 {
            z_offset = node_z_offset;
        }
        #[cfg(test)]
        if (def.flags & LPGR_FLAG_DIES_BELOW_SURFACE) != 0 {
            dies_below_surface = true;
        }
        #[cfg(test)]
        if (def.flags & LPGR_FLAG_DIES_WHEN_EMPTY) != 0 {
            dies_when_empty = true;
        }
        let is_light_dummy = def.local_light_tag.is_some() && def.target_count_base <= 1;
        let mut sprite_idx = None;
        if let Some(spri_bytes) = def.sprite_tag
            && !is_light_dummy
        {
            let phys = def
                .physics_tag
                .and_then(|p| tag_data(archive, b"phys", FourCC::new(p)))
                .and_then(|p_raw| PhysDef::from_bytes(&p_raw));
            #[cfg(all(test, feature = "slow-tests"))]
            let initial_radius = (def.initial_radius_base.max(0) as f32
                + def.initial_radius_delta.max(0) as f32 * 0.5)
                / 512.0;
            #[cfg(all(test, feature = "slow-tests"))]
            let use_owner_color = (def.flags & LPGR_FLAG_USE_OWNER_COLOR) != 0;
            #[cfg(all(test, feature = "slow-tests"))]
            let is_gas = matches!(phys, Some(PhysDef::ExplosiveGas { .. }));
            sprite_idx = Some(sprites.len());
            sprites.push(LpgrEmitterDesc {
                sprite_tag: FourCC::new(spri_bytes),
                def,
                phys,
                #[cfg(all(test, feature = "slow-tests"))]
                initial_radius,
                #[cfg(all(test, feature = "slow-tests"))]
                use_owner_color,
                #[cfg(all(test, feature = "slow-tests"))]
                is_gas,
            });
        }
        if let Some(loli_bytes) = def.local_light_tag {
            let lifespan_ticks =
                if (def.flags & LPGR_FLAG_HAS_LIFESPAN) != 0 && def.lifespan_base > 0 {
                    def.lifespan_base
                } else if (def.flags & LPGR_FLAG_HAS_DURATION) != 0 && def.duration_base > 0 {
                    def.duration_base
                } else {
                    0
                };
            lights.push(LpgrChainLight {
                sprite_idx,
                loli_tag: FourCC::new(loli_bytes),
                z_offset: node_z_offset,
                lifespan_ticks,
            });
        }
        cur = def.next_lpgr_tag.map(FourCC::new);
    }
    LpgrChainInfo {
        sprites,
        lights,
        z_offset,
        #[cfg(test)]
        dies_below_surface,
        #[cfg(test)]
        dies_when_empty,
    }
}

#[cfg(test)]
pub(super) fn world_xz_surface_y(
    mesh: &mandrake_tag::mesh::MeshTag,
    world_x: f32,
    world_z: f32,
) -> f32 {
    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;
    let fixed_x = ((half_w - world_x) * 512.0).round() as i32;
    let fixed_y = ((world_z + half_d) * 512.0).round() as i32;
    let surface_z = mandrake_m3_sim::physics::get_mesh_height(
        mesh,
        fixed_x,
        fixed_y,
        mandrake_m3_sim::physics::MeshHeightMode::Surface,
    );
    surface_z as f32 / 512.0
}

#[cfg(test)]
pub(super) fn lpgr_is_extinguished(
    mesh: &mandrake_tag::mesh::MeshTag,
    extinguished: &mut std::collections::HashSet<(DynamicEffectOwner, FourCC, usize)>,
    owner: DynamicEffectOwner,
    lpgr_tag: FourCC,
    slot: usize,
    world_pos: [f32; 3],
    chain: &LpgrChainInfo,
) -> bool {
    let key = (owner, lpgr_tag, slot);
    if chain.dies_when_empty && extinguished.contains(&key) {
        return true;
    }
    if chain.dies_below_surface {
        let emitter_y = world_pos[1] + chain.z_offset;
        let surface_y = world_xz_surface_y(mesh, world_pos[0], world_pos[2]);
        if emitter_y < surface_y {
            if chain.dies_when_empty {
                extinguished.insert(key);
            }
            return true;
        }
    }
    false
}

pub(super) type RawLpgrEmitter = ([f32; 3], LpgrEmitterDesc, f32, Option<[u8; 3]>);

pub(super) fn build_effect_system(
    archive: &TagArchive,
    mesh: &mandrake_tag::mesh::MeshTag,
    raw_emitters: &[RawLpgrEmitter],
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    billboard_renderer: &BillboardRenderer,
) -> Option<M3EffectSystem> {
    if raw_emitters.is_empty() {
        return None;
    }
    let mut images: Vec<image::RgbaImage> = Vec::new();
    let mut offsets: Vec<(i16, i16)> = Vec::new();
    let mut spri_cache: HashMap<FourCC, Option<CachedSpri>> = HashMap::new();
    let mut groups = Vec::new();

    for (idx, &(world_pos, desc, phase, owner_color)) in raw_emitters.iter().enumerate() {
        let spri_id = desc.sprite_tag;
        let Some(spri) = spri_cache
            .entry(spri_id)
            .or_insert_with(|| load_spri_into_atlas(archive, spri_id, &mut images, &mut offsets))
            .as_ref()
        else {
            continue;
        };
        let origin_fixed = lpgr_world_to_fixed(mesh, world_pos);
        let seed = lpgr_seed_from_phase(phase, idx as u32);
        let mut group = LpgrGroup::new(
            desc.def,
            desc.phys,
            Some(&spri.def),
            origin_fixed,
            0,
            owner_color,
            seed,
        );
        group.prewarm(
            Some(&spri.def),
            |fx, fy| surface_z_fixed(mesh, fx, fy),
            lpgr_prewarm_ticks(&desc.def),
        );
        let initial_group = group.clone();
        groups.push(M3StaticLpgr {
            world_pos,
            sprite_tag: spri_id,
            group,
            initial_group,
        });
    }

    if images.is_empty() || groups.is_empty() {
        return None;
    }

    let spri_cache: HashMap<FourCC, CachedSpri> = spri_cache
        .into_iter()
        .filter_map(|(k, v)| v.map(|s| (k, s)))
        .collect();
    let atlas = create_atlas_from_images_with_offsets(
        device,
        queue,
        &billboard_renderer.texture_bind_group_layout,
        &images,
        &offsets,
    );
    Some(M3EffectSystem {
        atlas,
        spri_cache,
        groups,
        last_tick: None,
        instances_buf: DynamicBillboardBuffer::default(),
        scratch_instances: Vec::new(),
    })
}
