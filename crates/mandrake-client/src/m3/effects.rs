use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_m3_render::lpgr::{LPGR_FLAG_HAS_DURATION, LPGR_FLAG_HAS_LIFESPAN};
use mandrake_m3_render::{
    LPGR_FLAG_DECREMENT_TARGET_ON_DEATH, LocalRng, LpgrDef, LpgrGroup, LpgrGroupState,
    LpgrTargetBounds, M3_BILLBOARD_FLAG_PREMULT_ADDITIVE, M3GroundMarkerDraw, M3LightningBoltDraw,
    M3LightningDef, M3LightningRenderer, M3LightningTextureSlot, PhysDef, SpriDef,
};
#[cfg(test)]
use mandrake_m3_render::{
    LPGR_FLAG_DIES_BELOW_SURFACE, LPGR_FLAG_DIES_WHEN_EMPTY, LPGR_FLAG_USE_OWNER_COLOR,
};
use mandrake_m3_sim::{M3LightningSnapshot, M3SimSnapshot};
use mandrake_render::{
    BillboardRenderer, RenderPipelineConfig, TextureAtlas, create_atlas_from_images_with_offsets,
    grow_atlas_from_images_with_offsets,
};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{GrspTag, LoliTag, SpriTag, TxstTag};
use mandrake_view::billboard::BillboardInstance;

use super::map::{M3Map, tag_data};
use super::skmd::{BoneEffectTag, interpolate_fixed_pos, m3_fixed_f32_to_world, m3_fixed_to_world};
use super::textures::decode_txst_m3_spri_rgba_at;

pub(super) const M3_GROUND_MARKER_LIFETIME_TICKS: u32 = 20;
pub(super) const M3_MAX_GROUND_MARKERS: usize = 256;

pub(super) const M3_BILLBOARD_FLAG_CYLINDRICAL: u32 = 8;

#[derive(Clone, Copy)]
pub(super) struct LpgrEmitterDesc {
    pub(super) sprite_tag: FourCC,
    pub(super) def: LpgrDef,
    pub(super) phys: Option<PhysDef>,
    #[cfg(test)]
    #[allow(dead_code)]
    pub(super) initial_radius: f32,
    #[cfg(test)]
    #[allow(dead_code)]
    pub(super) use_owner_color: bool,
    #[cfg(test)]
    #[allow(dead_code)]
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
pub(super) type TrackedProjectile = (FourCC, [f32; 3], Option<[u8; 3]>);

pub(super) struct DynamicBoneEffect {
    pub(super) owner: DynamicEffectOwner,
    pub(super) slot: usize,
    pub(super) pos: [f32; 3],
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
            let idx = images.len();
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

#[derive(Default)]
pub(super) struct DynamicBillboardBuffer {
    pub(super) buffer: Option<wgpu::Buffer>,
    pub(super) capacity: usize,
    pub(super) count: u32,
}

impl DynamicBillboardBuffer {
    pub(super) const INSTANCE_BYTES: usize = std::mem::size_of::<BillboardInstance>();

    pub(super) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: &[BillboardInstance],
    ) {
        self.count = instances.len() as u32;
        if instances.is_empty() {
            return;
        }
        let bytes = mandrake_m3_render::billboard_instances_as_bytes(instances);
        if instances.len() > self.capacity || self.buffer.is_none() {
            let new_cap = instances.len().next_power_of_two().max(64);
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("M3 Dynamic Billboard Instance Buffer"),
                size: (new_cap * Self::INSTANCE_BYTES) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buf, 0, bytes);
            self.buffer = Some(buf);
            self.capacity = new_cap;
        } else if let Some(buf) = self.buffer.as_ref() {
            queue.write_buffer(buf, 0, bytes);
        }
    }

    pub(super) fn clear(&mut self) {
        self.count = 0;
    }

    pub(super) fn as_slice(&self) -> Option<(&wgpu::Buffer, u32)> {
        (self.count > 0)
            .then_some(self.buffer.as_ref())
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
    pub(super) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &mut BillboardRenderer,
        mesh: &mandrake_tag::mesh::MeshTag,
        sim_tick: u32,
        render_alpha: f32,
        camera_target: [f32; 3],
        cull_radius_sq: f32,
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
        for entry in &mut self.groups {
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
            #[cfg(test)]
            let initial_radius = (def.initial_radius_base.max(0) as f32
                + def.initial_radius_delta.max(0) as f32 * 0.5)
                / 512.0;
            #[cfg(test)]
            let use_owner_color = (def.flags & LPGR_FLAG_USE_OWNER_COLOR) != 0;
            #[cfg(test)]
            let is_gas = matches!(phys, Some(PhysDef::ExplosiveGas { .. }));
            sprite_idx = Some(sprites.len());
            sprites.push(LpgrEmitterDesc {
                sprite_tag: FourCC::new(spri_bytes),
                def,
                phys,
                #[cfg(test)]
                initial_radius,
                #[cfg(test)]
                use_owner_color,
                #[cfg(test)]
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

pub(super) struct M3GrspSlotData {
    pub(super) img_idx: usize,
    pub(super) base_w: f32,
    pub(super) base_h: f32,
    pub(super) anchor: [f32; 2],
    pub(super) density: u16,
    pub(super) mask_w: usize,
    pub(super) mask_h: usize,
    pub(super) mask_pixels: Vec<u8>,
    pub(super) colors: Vec<[f32; 4]>,
    pub(super) scales: Vec<f32>,
}

pub(super) struct M3GrspSystem {
    pub(super) atlas: TextureAtlas,
    pub(super) slots: Vec<M3GrspSlotData>,
    pub(super) last_chunk: Option<(i32, i32)>,
    pub(super) instances_buf: DynamicBillboardBuffer,
    pub(super) scratch_instances: Vec<BillboardInstance>,
}

pub(super) fn grsp_hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

pub(super) fn sample_grsp_keyframe(
    colors: &[[f32; 4]],
    scales: &[f32],
    phase: f32,
) -> ([f32; 4], f32) {
    let color = match colors.len() {
        0 => [1.0; 4],
        1 => colors[0],
        n => {
            let scaled = phase.clamp(0.0, 0.999_999) * n as f32;
            let i0 = (scaled as usize) % n;
            let i1 = (i0 + 1) % n;
            let t = scaled.fract();
            let c0 = colors[i0];
            let c1 = colors[i1];
            [
                (c0[0] + (c1[0] - c0[0]) * t).clamp(0.0, 1.0),
                (c0[1] + (c1[1] - c0[1]) * t).clamp(0.0, 1.0),
                (c0[2] + (c1[2] - c0[2]) * t).clamp(0.0, 1.0),
                (c0[3] + (c1[3] - c0[3]) * t).clamp(0.0, 1.0),
            ]
        }
    };
    let scale = match scales.len() {
        0 => 1.0,
        1 => scales[0].max(0.05),
        n => {
            let scaled = phase.clamp(0.0, 0.999_999) * n as f32;
            let i0 = (scaled as usize) % n;
            let i1 = (i0 + 1) % n;
            let t = scaled.fract();
            (scales[i0] + (scales[i1] - scales[i0]) * t).max(0.05)
        }
    };
    (color, scale)
}

impl M3GrspSystem {
    pub(super) const CHUNK_RADIUS: i32 = 3;
    pub(super) const MAX_VISIBLE_INSTANCES: usize = 48_000;

    pub(super) fn new(
        map: &M3Map,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &BillboardRenderer,
    ) -> Option<Self> {
        let grsp_id = map.mesh.ground_sprites_tag?;
        let raw = tag_data(&map.archive, b"grsp", grsp_id)?;
        let grsp = GrspTag::from_bytes(&raw).ok()?;

        let mut images: Vec<image::RgbaImage> = Vec::new();
        let mut offsets: Vec<(i16, i16)> = Vec::new();
        let mut slots: Vec<M3GrspSlotData> = Vec::new();

        for slot in &grsp.slots {
            if slot.density == 0 || slot.mask_jfif.is_empty() {
                continue;
            }
            let Some(tag_id) = slot.sprite_or_model_tag else {
                continue;
            };
            let Some(spri_raw) = tag_data(&map.archive, b"spri", tag_id) else {
                continue;
            };
            let Ok(spri) = SpriTag::from_bytes(&spri_raw) else {
                continue;
            };
            let Some(layer) = spri.layers.first() else {
                continue;
            };
            let Some(txst_id) = layer.texture_stack else {
                continue;
            };
            let Some((w, h, rgba)) = decode_txst_m3_spri_rgba_at(
                &map.archive,
                txst_id,
                layer.stack_index as usize,
                layer.texture_index as usize,
            ) else {
                continue;
            };
            let Some(img) = image::RgbaImage::from_raw(w, h, rgba) else {
                continue;
            };
            let Ok(Some(mask)) = slot.decode_density_mask() else {
                continue;
            };
            if mask.width == 0 || mask.height == 0 {
                continue;
            }

            let min_x = layer
                .quad_xy
                .iter()
                .map(|p| p[0])
                .fold(f32::INFINITY, f32::min);
            let max_x = layer
                .quad_xy
                .iter()
                .map(|p| p[0])
                .fold(f32::NEG_INFINITY, f32::max);
            let min_y = layer
                .quad_xy
                .iter()
                .map(|p| p[1])
                .fold(f32::INFINITY, f32::min);
            let max_y = layer
                .quad_xy
                .iter()
                .map(|p| p[1])
                .fold(f32::NEG_INFINITY, f32::max);
            let base_w = (max_x - min_x).abs().max(0.05);
            let base_h = (max_y - min_y).abs().max(0.05);
            let anchor_x = (-min_x / base_w).clamp(0.0, 1.0);
            let anchor_y = (-min_y / base_h).clamp(0.0, 1.0);

            let (colors, scales) = if let Some(anim) = spri.animations.first() {
                (anim.colors.clone(), anim.scales.clone())
            } else {
                (vec![[1.0; 4]], vec![1.0])
            };

            let img_idx = images.len();
            images.push(img);
            offsets.push(((w / 2) as i16, h as i16));
            slots.push(M3GrspSlotData {
                img_idx,
                base_w,
                base_h,
                anchor: [anchor_x, anchor_y],
                density: slot.density,
                mask_w: usize::from(mask.width),
                mask_h: usize::from(mask.height),
                mask_pixels: mask.pixels,
                colors,
                scales,
            });
        }

        if images.is_empty() || slots.is_empty() {
            return None;
        }

        let atlas = create_atlas_from_images_with_offsets(
            device,
            queue,
            &billboard_renderer.texture_bind_group_layout,
            &images,
            &offsets,
        );

        Some(Self {
            atlas,
            slots,
            last_chunk: None,
            instances_buf: DynamicBillboardBuffer::default(),
            scratch_instances: Vec::new(),
        })
    }

    pub(super) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &mut BillboardRenderer,
        mesh: &mandrake_tag::mesh::MeshTag,
        camera_target: [f32; 3],
    ) {
        let cw = i32::from(mesh.cell_width);
        let ch = i32::from(mesh.cell_height);
        if cw <= 0 || ch <= 0 {
            return;
        }
        let half_w = cw as f32 * 0.5;
        let half_d = ch as f32 * 0.5;
        let cam_col = (half_w - camera_target[0]).floor() as i32;
        let cam_row = (camera_target[2] + half_d).floor() as i32;
        let chunk = (cam_col >> 4, cam_row >> 4);
        if self.last_chunk == Some(chunk) {
            return;
        }
        self.last_chunk = Some(chunk);

        let max_chunk_x = (cw - 1) >> 4;
        let max_chunk_y = (ch - 1) >> 4;
        let mut chunks: Vec<(i32, i32, i32)> = Vec::new();
        for dy in -Self::CHUNK_RADIUS..=Self::CHUNK_RADIUS {
            let cy_c = chunk.1 + dy;
            if cy_c < 0 || cy_c > max_chunk_y {
                continue;
            }
            for dx in -Self::CHUNK_RADIUS..=Self::CHUNK_RADIUS {
                let cx_c = chunk.0 + dx;
                if cx_c < 0 || cx_c > max_chunk_x {
                    continue;
                }
                chunks.push((dx * dx + dy * dy, cx_c, cy_c));
            }
        }
        chunks.sort_unstable_by_key(|&(d2, cx_c, cy_c)| (d2, cy_c, cx_c));

        self.scratch_instances.clear();
        for &(_, cx_c, cy_c) in &chunks {
            if self.scratch_instances.len() >= Self::MAX_VISIBLE_INSTANCES {
                break;
            }
            let min_x = (cx_c * 16).clamp(0, cw);
            let max_x = ((cx_c + 1) * 16).clamp(0, cw);
            let min_y = (cy_c * 16).clamp(0, ch);
            let max_y = ((cy_c + 1) * 16).clamp(0, ch);

            for (slot_idx, slot) in self.slots.iter().enumerate() {
                let Some(frame) = self.atlas.frames.get(slot.img_idx) else {
                    continue;
                };
                let trials = usize::from(slot.density).min(64);
                for cy in min_y..max_y {
                    let my = ((cy as usize) * slot.mask_h / (ch as usize)).min(slot.mask_h - 1);
                    for cx in min_x..max_x {
                        if self.scratch_instances.len() >= Self::MAX_VISIBLE_INSTANCES {
                            break;
                        }
                        let mx = slot.mask_w
                            - 1
                            - ((cx as usize) * slot.mask_w / (cw as usize)).min(slot.mask_w - 1);
                        let luma = slot.mask_pixels[my * slot.mask_w + mx];
                        if luma < 8 {
                            continue;
                        }
                        let threshold = u32::from(luma) * 257;
                        let cell_seed = (cx as u32).wrapping_mul(374_761_393)
                            ^ (cy as u32).wrapping_mul(668_265_263)
                            ^ (slot_idx as u32).wrapping_mul(2_246_822_519);
                        for t in 0..trials {
                            let h = grsp_hash(
                                cell_seed.wrapping_add((t as u32).wrapping_mul(1_640_531_527)),
                            );
                            if (h & 0xffff) >= threshold {
                                continue;
                            }
                            let h2 = grsp_hash(h ^ 0x9e37_79b9);
                            let jx = ((h2 & 0x1ff) as f32) / 512.0;
                            let jz = (((h2 >> 9) & 0x1ff) as f32) / 512.0;
                            let phase = (((h2 >> 18) & 0xff) as f32) / 256.0;
                            let (tint, kf_scale) =
                                sample_grsp_keyframe(&slot.colors, &slot.scales, phase);
                            let col = cx as f32 + jx;
                            let row = cy as f32 + jz;
                            let y = mesh.terrain_height_at(col, row);
                            self.scratch_instances.push(BillboardInstance {
                                position: [half_w - col, y, row - half_d],
                                flags: M3_BILLBOARD_FLAG_CYLINDRICAL
                                    | M3_BILLBOARD_FLAG_PREMULT_ADDITIVE,
                                size: [slot.base_w * kf_scale, slot.base_h * kf_scale],
                                uv_min: frame.uv_min,
                                uv_max: frame.uv_max,
                                tint,
                                anchor: slot.anchor,
                                media: [0.0; 4],
                                shade_kpqr: [1.0, 0.0, 0.0, 0.0],
                                shade_xyz: [0.0; 4],
                            });
                            if self.scratch_instances.len() >= Self::MAX_VISIBLE_INSTANCES {
                                break;
                            }
                        }
                    }
                    if self.scratch_instances.len() >= Self::MAX_VISIBLE_INSTANCES {
                        break;
                    }
                }
            }
        }

        let _ = billboard_renderer;
        self.instances_buf
            .upload(device, queue, &self.scratch_instances);
    }
}

const M3_WEATHER_BOX_CELLS: f32 = 32.0;
const M3_WEATHER_MAX_SPLASHES: usize = 96;

pub(super) fn effective_weather_density_at(
    clock_density: Option<u16>,
    density_mult: i16,
    spatial_density: [i16; 4],
    mesh_cells: (u16, u16),
    obs_cell: (i32, i32),
) -> u16 {
    let base = i64::from(clock_density.unwrap_or(0xffff));
    let width = i32::from(mesh_cells.0);
    let height = i32::from(mesh_cells.1);
    let spatial = if width > 0 && height > 0 {
        let cx = obs_cell.0.clamp(0, width) as i16;
        let cy = obs_cell.1.clamp(0, height) as i16;
        let x_frac = ((i32::from(cx) << 8) / width) as i16;
        let x_dens = spatial_density[0].wrapping_add(
            (((i32::from(spatial_density[1]) - i32::from(spatial_density[0])) * i32::from(x_frac))
                >> 8) as i16,
        );
        let y_frac = ((i32::from(cy) << 8) / height) as i16;
        let y_dens = spatial_density[2].wrapping_add(
            (((i32::from(spatial_density[3]) - i32::from(spatial_density[2])) * i32::from(y_frac))
                >> 8) as i16,
        );
        ((base * i64::from(x_dens) * i64::from(y_dens)) >> 16).clamp(0, 0xffff)
    } else {
        base
    };
    ((spatial * i64::from(density_mult)) >> 8).clamp(0, 0xffff) as u16
}

#[cfg(test)]
pub(super) fn effective_weather_density(clock_density: Option<u16>, density_mult: i16) -> u16 {
    effective_weather_density_at(clock_density, density_mult, [0x100; 4], (0, 0), (0, 0))
}

fn parse_weather_spatial_density(part_raw: &[u8]) -> [i16; 4] {
    if part_raw.len() < 0x3c {
        return [0x100; 4];
    }
    [
        i16::from_be_bytes([part_raw[0x34], part_raw[0x35]]),
        i16::from_be_bytes([part_raw[0x36], part_raw[0x37]]),
        i16::from_be_bytes([part_raw[0x38], part_raw[0x39]]),
        i16::from_be_bytes([part_raw[0x3a], part_raw[0x3b]]),
    ]
}

pub(super) fn target_weather_count(def_count: i16, eff_density: u16) -> usize {
    ((i32::from(def_count.max(0)) * i32::from(eff_density)) >> 16).max(0) as usize
}

pub(super) struct M3WeatherSplashEmitter {
    pub(super) desc: LpgrEmitterDesc,
    pub(super) spri: CachedSpri,
    pub(super) groups: Vec<LpgrGroup>,
    pub(super) rng: LocalRng,
    pub(super) last_tick: Option<u32>,
}

#[derive(Clone, Copy)]
pub(super) struct WeatherParticleSeed {
    rx: f32,
    rz: f32,
    ry: f32,
    rvx: f32,
    rvz: f32,
    rvy: f32,
    anim_phase: f32,
}

impl WeatherParticleSeed {
    fn from_index(i: usize) -> Self {
        let h1 = grsp_hash((i as u32).wrapping_mul(2_654_435_761) ^ 0x517c_c1b7);
        let h2 = grsp_hash(h1 ^ 0x9e37_79b9);
        let h3 = grsp_hash(h2 ^ 0x85eb_ca6b);
        Self {
            rx: ((h1 & 0xffff) as f32) / 65536.0,
            rz: (((h1 >> 16) & 0xffff) as f32) / 65536.0,
            ry: ((h2 & 0xffff) as f32) / 65536.0,
            rvx: (((h2 >> 16) & 0xff) as f32) / 256.0,
            rvz: (((h2 >> 24) & 0xff) as f32) / 256.0,
            rvy: ((h3 & 0xff) as f32) / 256.0,
            anim_phase: (((h3 >> 8) & 0xffff) as f32) * (1.0 / 64.0),
        }
    }
}

pub(super) struct M3WeatherRain {
    pub(super) atlas: TextureAtlas,
    pub(super) def: crate::particles::ParticleDefinition,
    pub(super) spatial_density: [i16; 4],
    pub(super) spri: CachedSpri,
    pub(super) spri_total_dur: f32,
    pub(super) splash: Option<M3WeatherSplashEmitter>,
    pub(super) particle_seeds: Vec<WeatherParticleSeed>,
    pub(super) instances_buf: DynamicBillboardBuffer,
    pub(super) scratch_instances: Vec<BillboardInstance>,
}

struct WeatherSpriSample {
    frame_idx: usize,
    size: [f32; 2],
    anchor: [f32; 2],
    color: [f32; 4],
    rot_rad: f32,
}

fn weather_spri_total_dur(spri: &CachedSpri) -> f32 {
    let Some(anim) = spri.def.anims.first() else {
        return 0.0;
    };
    let nkf = anim.colors.len();
    anim.durations
        .iter()
        .take(nkf)
        .map(|&d| d.max(1) as f32)
        .sum()
}

fn sample_spri_weather_frame(
    spri: &CachedSpri,
    total_dur: f32,
    phase_ticks: f32,
) -> Option<WeatherSpriSample> {
    let anim = spri.def.anims.first()?;
    let nkf = anim.colors.len();
    if nkf == 0 {
        return None;
    }
    let mut rem = if total_dur > 0.0 {
        phase_ticks.rem_euclid(total_dur)
    } else {
        0.0
    };
    let mut kf = 0usize;
    let mut frac = 0.0f32;
    for i in 0..nkf {
        let d = anim.durations.get(i).copied().unwrap_or(1).max(1) as f32;
        if rem < d || i + 1 == nkf {
            kf = i;
            frac = (rem / d).clamp(0.0, 1.0);
            break;
        }
        rem -= d;
    }
    let next_kf = if kf + 1 < nkf {
        kf + 1
    } else if (anim.flags & 2) != 0 {
        kf
    } else {
        0
    };
    let c0 = anim.colors[kf];
    let c1 = anim.colors[next_kf];
    let color = [
        c0[0] + (c1[0] - c0[0]) * frac,
        c0[1] + (c1[1] - c0[1]) * frac,
        c0[2] + (c1[2] - c0[2]) * frac,
        c0[3] + (c1[3] - c0[3]) * frac,
    ];
    let s0 = anim.scales.get(kf).copied().unwrap_or(1.0);
    let s1 = anim.scales.get(next_kf).copied().unwrap_or(s0);
    let scale = (s0 + (s1 - s0) * frac).max(1e-4);
    let r0 = anim.rotations_rad.get(kf).copied().unwrap_or(0.0);
    let r1 = anim.rotations_rad.get(next_kf).copied().unwrap_or(r0);
    let rot_rad = -(r0 + (r1 - r0) * frac).rem_euclid(std::f32::consts::TAU);

    let layer_idx = anim.layer_indices.get(kf).copied().unwrap_or(0);
    let layer = spri
        .def
        .layers
        .get(layer_idx)
        .or_else(|| spri.def.layers.first())?;
    let frame_idx = spri
        .layer_frames
        .get(layer_idx.min(spri.layer_frames.len().saturating_sub(1)))
        .copied()
        .flatten()?;
    Some(WeatherSpriSample {
        frame_idx,
        size: [layer.base_size[0] * scale, layer.base_size[1] * scale],
        anchor: layer.anchor,
        color,
        rot_rad,
    })
}

fn normalize_weather_splash_spri(spri: &mut SpriDef, lpgr: &LpgrDef) {
    if (lpgr.flags & LPGR_FLAG_HAS_LIFESPAN) == 0 || lpgr.lifespan_base <= 0 {
        return;
    }
    for anim in &mut spri.anims {
        let len = anim.durations.len();
        if len < 2 || (anim.flags & 2) == 0 || anim.loop_count > 1 {
            continue;
        }
        let prefix_dur: i32 = anim.durations[..len - 1]
            .iter()
            .copied()
            .fold(0i32, |acc, d| acc.saturating_add(d.max(0)));
        let remaining = lpgr.lifespan_base.saturating_sub(prefix_dur);
        let last_dur = anim.durations[len - 1];
        if remaining <= 0 || last_dur <= remaining {
            continue;
        }
        // The retail splash sprite's final keyframe is a clamped hold longer than the particle's
        // lifespan, which otherwise freezes the ripple until it pops out. Turn that tail into a
        // continuous outward expansion and fade-out over the remaining lifespan.
        anim.durations[len - 1] = remaining;
        let last_layer = anim.layer_indices.last().copied().unwrap_or(0);
        let last_rot = anim.rotations_rad.last().copied().unwrap_or(0.0);
        let last_scale = anim.scales.last().copied().unwrap_or(1.0);
        let prev_scale = anim.scales[len - 2];
        let end_scale = if last_scale > prev_scale {
            last_scale + (last_scale - prev_scale) * 2.0
        } else {
            last_scale * 1.5
        };
        anim.layer_indices.push(last_layer);
        anim.durations.push(1);
        anim.colors.push([0.0, 0.0, 0.0, 0.0]);
        anim.rotations_rad.push(last_rot);
        anim.scales.push(end_scale);
    }
}

fn cell_has_open_water(cell: &mandrake_tag::Myth2Cell) -> bool {
    (cell.flags & 0x4000) == 0
        && (cell.flags & 0x1800) != 0
        && cell.media_height > cell.physical_height
}

impl M3WeatherRain {
    pub(super) fn new(
        map: &M3Map,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &BillboardRenderer,
    ) -> Option<Self> {
        let weather_id = map.mesh.weather_tag?;
        let part_raw = tag_data(&map.archive, b"part", weather_id)?;
        let def = crate::particles::ParticleDefinition::parse_m3(&part_raw)?;
        let spatial_density = parse_weather_spatial_density(&part_raw);
        let mut images = Vec::new();
        let mut offsets = Vec::new();
        let spri = load_spri_into_atlas(
            &map.archive,
            def.collection_reference,
            &mut images,
            &mut offsets,
        )?;
        let splash = def.splash_group.and_then(|splash_id| {
            let chain = walk_lpgr_chain(&map.archive, splash_id);
            let desc = chain.sprites.first().copied()?;
            let mut splash_spri =
                load_spri_into_atlas(&map.archive, desc.sprite_tag, &mut images, &mut offsets)?;
            normalize_weather_splash_spri(&mut splash_spri.def, &desc.def);
            Some(M3WeatherSplashEmitter {
                desc,
                spri: splash_spri,
                groups: Vec::new(),
                rng: LocalRng::new(u32::from_be_bytes(weather_id.0) ^ 0x51a5_0001),
                last_tick: None,
            })
        });
        let atlas = create_atlas_from_images_with_offsets(
            device,
            queue,
            &billboard_renderer.texture_bind_group_layout,
            &images,
            &offsets,
        );
        let spri_total_dur = weather_spri_total_dur(&spri);
        let initial_count = def.count.max(0) as usize;
        let particle_seeds = (0..initial_count)
            .map(WeatherParticleSeed::from_index)
            .collect();
        Some(Self {
            atlas,
            def,
            spatial_density,
            spri,
            spri_total_dur,
            splash,
            particle_seeds,
            instances_buf: DynamicBillboardBuffer::default(),
            scratch_instances: Vec::new(),
        })
    }

    pub(super) fn is_snow(&self) -> bool {
        self.spri
            .def
            .layers
            .first()
            .is_some_and(|l| l.base_size[0] > 0.0 && l.base_size[1] <= l.base_size[0] * 1.5)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &mut BillboardRenderer,
        mesh: &mandrake_tag::mesh::MeshTag,
        camera_eye: [f32; 3],
        camera_target: [f32; 3],
        sim_tick: u32,
        render_alpha: f32,
        snapshot: Option<&M3SimSnapshot>,
    ) {
        let clock_density = snapshot.and_then(|s| s.particle_clock_density);
        let density_mult = snapshot.map_or(0x100, |s| s.particle_density_mult);
        let wind = snapshot.map_or([0, 0, 0], |s| s.wind_velocity);
        let cw = i32::from(mesh.cell_width);
        let ch = i32::from(mesh.cell_height);
        let half_w = f32::from(mesh.cell_width) * 0.5;
        let half_d = f32::from(mesh.cell_height) * 0.5;
        let obs_col = (half_w - camera_eye[0]).floor() as i32;
        let obs_row = (camera_eye[2] + half_d).floor() as i32;
        let eff_density = effective_weather_density_at(
            clock_density,
            density_mult,
            self.spatial_density,
            (mesh.cell_width, mesh.cell_height),
            (obs_col, obs_row),
        );
        let count = target_weather_count(self.def.count, eff_density);

        let top = f32::from(self.def.top) / 512.0;
        let floor = f32::from(self.def.floor) / 512.0;
        let height_span = (top - floor).max(2.0);
        let t = sim_tick as f32 + render_alpha.clamp(0.0, 1.0);

        let vx_base = (self.def.velocity[0] + wind[0]) as f32 / (65536.0 * 512.0);
        let vz_base = (self.def.velocity[1] + wind[1]) as f32 / (65536.0 * 512.0);
        let vy_base = (self.def.velocity[2] + wind[2]) as f32 / (65536.0 * 512.0);
        let vx_range = self.def.velocity_range[0] as f32 / (65536.0 * 512.0);
        let vz_range = self.def.velocity_range[1] as f32 / (65536.0 * 512.0);
        let vy_range = self.def.velocity_range[2] as f32 / (65536.0 * 512.0);

        let fwd_raw = [
            camera_target[0] - camera_eye[0],
            camera_target[1] - camera_eye[1],
            camera_target[2] - camera_eye[2],
        ];
        let fwd_len =
            (fwd_raw[0] * fwd_raw[0] + fwd_raw[1] * fwd_raw[1] + fwd_raw[2] * fwd_raw[2]).sqrt();
        let fwd = if fwd_len > 1e-4 {
            [
                fwd_raw[0] / fwd_len,
                fwd_raw[1] / fwd_len,
                fwd_raw[2] / fwd_len,
            ]
        } else {
            [0.0, 0.0, 1.0]
        };

        let min_depth = (self.def.min_depth as f32 / 512.0).max(0.0);
        let fade_start = (self.def.fade_start as f32 / 512.0).max(min_depth);
        let fade_end = (self.def.fade_end as f32 / 512.0).max(fade_start + 1.0);

        let box_x0 = camera_target[0] - M3_WEATHER_BOX_CELLS * 0.5;
        let box_z0 = camera_target[2] - M3_WEATHER_BOX_CELLS * 0.5;

        if self.particle_seeds.len() < count {
            let start = self.particle_seeds.len();
            self.particle_seeds
                .extend((start..count).map(WeatherParticleSeed::from_index));
        }
        self.scratch_instances.clear();
        let inv_fade_span = 1.0 / (fade_end - fade_start);

        for seed in &self.particle_seeds[..count] {
            let vx = vx_base
                + if vx_range > 0.0 {
                    seed.rvx * vx_range
                } else {
                    0.0
                };
            let vz = vz_base
                + if vz_range > 0.0 {
                    seed.rvz * vz_range
                } else {
                    0.0
                };
            let vy = vy_base
                + if vy_range > 0.0 {
                    seed.rvy * vy_range
                } else {
                    0.0
                };

            let wx = box_x0
                + (seed.rx * M3_WEATHER_BOX_CELLS - vx * t - box_x0)
                    .rem_euclid(M3_WEATHER_BOX_CELLS);
            let wz = box_z0
                + (seed.rz * M3_WEATHER_BOX_CELLS + vz * t - box_z0)
                    .rem_euclid(M3_WEATHER_BOX_CELLS);
            if cw > 0 && ch > 0 {
                let col = (half_w - wx).floor() as i32;
                let row = (wz + half_d).floor() as i32;
                if col < 0 || col >= cw || row < 0 || row >= ch {
                    continue;
                }
                let cell_idx = (row as usize) * (cw as usize) + (col as usize);
                if mesh
                    .cells
                    .get(cell_idx)
                    .is_some_and(|c| (c.flags & 0x4000) != 0)
                {
                    continue;
                }
            }
            let ly = floor + (seed.ry * height_span + vy * t).rem_euclid(height_span);
            let wy = camera_target[1] + ly;

            let depth = (wx - camera_eye[0]) * fwd[0]
                + (wy - camera_eye[1]) * fwd[1]
                + (wz - camera_eye[2]) * fwd[2];
            if depth < min_depth || depth >= fade_end {
                continue;
            }
            let fade = if depth > fade_start {
                ((fade_end - depth) * inv_fade_span).clamp(0.0, 1.0)
            } else {
                1.0
            };

            let Some(sample) =
                sample_spri_weather_frame(&self.spri, self.spri_total_dur, t + seed.anim_phase)
            else {
                continue;
            };
            let Some(frame) = self.atlas.frames.get(sample.frame_idx) else {
                continue;
            };
            self.scratch_instances.push(BillboardInstance {
                position: [wx, wy, wz],
                flags: M3_BILLBOARD_FLAG_PREMULT_ADDITIVE,
                size: sample.size,
                uv_min: frame.uv_min,
                uv_max: frame.uv_max,
                tint: [
                    sample.color[0] * fade,
                    sample.color[1] * fade,
                    sample.color[2] * fade,
                    0.0,
                ],
                anchor: sample.anchor,
                media: [sample.rot_rad, 0.0, 0.0, 0.0],
                shade_kpqr: [1.0, 0.0, 0.0, 0.0],
                shade_xyz: [0.0; 4],
            });
        }

        self.update_splashes(mesh, camera_target, sim_tick, render_alpha, eff_density);

        let _ = billboard_renderer;
        self.instances_buf
            .upload(device, queue, &self.scratch_instances);
    }

    fn update_splashes(
        &mut self,
        mesh: &mandrake_tag::mesh::MeshTag,
        camera_target: [f32; 3],
        sim_tick: u32,
        render_alpha: f32,
        eff_density: u16,
    ) {
        let Some(splash) = self.splash.as_mut() else {
            return;
        };
        let cw = i32::from(mesh.cell_width);
        let ch = i32::from(mesh.cell_height);
        if cw <= 0 || ch <= 0 {
            return;
        }
        let half_w = f32::from(mesh.cell_width) * 0.5;
        let half_d = f32::from(mesh.cell_height) * 0.5;

        let ticks_to_step = match splash.last_tick {
            None => 24,
            Some(prev) if sim_tick < prev => {
                splash.groups.clear();
                24
            }
            Some(prev) => (sim_tick - prev).min(15),
        };
        splash.last_tick = Some(sim_tick);

        let period = self.def.splash_period.max(1) as u32;
        let tries = (self.def.splash_tries.max(0) as usize)
            .saturating_mul(8)
            .min(32);
        let spawn_threshold = if eff_density == 0 || tries == 0 {
            0
        } else {
            (u32::from(eff_density) / period).min(0xffff)
        };

        for _ in 0..ticks_to_step {
            for g in &mut splash.groups {
                g.step_tick(Some(&splash.spri.def), |fx, fy| {
                    surface_z_fixed(mesh, fx, fy)
                });
            }
            splash.groups.retain(|g| g.state != LpgrGroupState::Dead);

            if spawn_threshold > 0 && splash.groups.len() < M3_WEATHER_MAX_SPLASHES {
                for _ in 0..tries {
                    if splash.groups.len() >= M3_WEATHER_MAX_SPLASHES {
                        break;
                    }
                    let rx = f32::from(splash.rng.next_u16()) / 65536.0;
                    let rz = f32::from(splash.rng.next_u16()) / 65536.0;
                    let wx = camera_target[0] + (rx - 0.5) * M3_WEATHER_BOX_CELLS;
                    let wz = camera_target[2] + (rz - 0.5) * M3_WEATHER_BOX_CELLS;
                    let col = (half_w - wx).floor() as i32;
                    let row = (wz + half_d).floor() as i32;
                    if col < 0 || col >= cw || row < 0 || row >= ch {
                        continue;
                    }
                    let cell_idx = (row as usize) * (cw as usize) + (col as usize);
                    let Some(cell) = mesh.cells.get(cell_idx) else {
                        continue;
                    };
                    if !cell_has_open_water(cell) {
                        continue;
                    }
                    if u32::from(splash.rng.next_u16()) >= spawn_threshold {
                        continue;
                    }
                    let origin = [
                        ((half_w - wx) * 512.0).round() as i32,
                        ((wz + half_d) * 512.0).round() as i32,
                        i32::from(cell.media_height),
                    ];
                    let seed =
                        u32::from(splash.rng.next_u16()) | (u32::from(splash.rng.next_u16()) << 16);
                    let mut group = LpgrGroup::new(
                        splash.desc.def,
                        splash.desc.phys,
                        Some(&splash.spri.def),
                        origin,
                        0,
                        None,
                        seed,
                    );
                    group.step_tick(Some(&splash.spri.def), |fx, fy| {
                        surface_z_fixed(mesh, fx, fy)
                    });
                    splash.groups.push(group);
                }
            }
        }

        for g in &splash.groups {
            g.emit_billboards(
                &splash.spri.def,
                |layer_idx| {
                    let frame_idx = splash.spri.layer_frames.get(layer_idx).copied().flatten()?;
                    self.atlas.frames.get(frame_idx)
                },
                |fx, fy, fz| m3_fixed_f32_to_world(mesh, fx, fy, fz),
                render_alpha,
                &mut self.scratch_instances,
            );
        }
    }
}

pub(super) struct DynamicLpgrInput {
    pub(super) key: DynamicLpgrKey,
    pub(super) world_pos: [f32; 3],
    pub(super) desc: LpgrEmitterDesc,
    pub(super) phase: f32,
    pub(super) owner_color: Option<[u8; 3]>,
}

pub(super) struct DetachedLpgr {
    pub(super) chain_id: u64,
    pub(super) chain_idx: usize,
    pub(super) world_pos: [f32; 3],
    pub(super) z_offset: f32,
    pub(super) phase: f32,
    pub(super) sprite_tag: FourCC,
    pub(super) group: LpgrGroup,
    pub(super) loli_tag: Option<FourCC>,
}

pub(super) struct DetachedLight {
    pub(super) world_pos: [f32; 3],
    pub(super) z_offset: f32,
    pub(super) phase: f32,
    pub(super) loli_tag: FourCC,
    pub(super) age_ticks: u32,
    pub(super) fade_in_ticks: u32,
    pub(super) hold_ticks: u32,
    pub(super) fade_out_ticks: u32,
}

impl DetachedLight {
    pub(super) fn intensity_scale(&self) -> f32 {
        let total = self.fade_in_ticks + self.hold_ticks + self.fade_out_ticks;
        if total == 0 || self.age_ticks >= total {
            return 0.0;
        }
        if self.fade_in_ticks > 0 && self.age_ticks < self.fade_in_ticks {
            ((self.age_ticks + 1) as f32 / self.fade_in_ticks as f32).clamp(0.0, 1.0)
        } else if self.age_ticks < self.fade_in_ticks + self.hold_ticks {
            1.0
        } else if self.fade_out_ticks > 0 {
            let elapsed = self.age_ticks - self.fade_in_ticks - self.hold_ticks;
            (1.0 - elapsed as f32 / self.fade_out_ticks as f32).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub(super) fn is_alive(&self) -> bool {
        self.age_ticks < self.fade_in_ticks + self.hold_ticks + self.fade_out_ticks
    }
}

pub(super) struct M3DynamicEffects {
    pub(super) images: Vec<image::RgbaImage>,
    pub(super) offsets: Vec<(i16, i16)>,
    pub(super) spri_cache: HashMap<FourCC, Option<CachedSpri>>,
    pub(super) groups: HashMap<DynamicLpgrKey, (FourCC, LpgrGroup)>,
    pub(super) detached_groups: Vec<DetachedLpgr>,
    pub(super) next_chain_id: u64,
    pub(super) detached_standalone_lights: Vec<DetachedLight>,
    pub(super) last_tick: Option<u32>,
    pub(super) atlas: Option<TextureAtlas>,
    pub(super) dirty: bool,
    pub(super) instances_buf: DynamicBillboardBuffer,
    pub(super) scratch_instances: Vec<BillboardInstance>,
    pub(super) scratch_active_keys: std::collections::HashSet<DynamicLpgrKey>,
}

impl M3DynamicEffects {
    pub(super) fn new() -> Self {
        Self {
            images: Vec::new(),
            offsets: Vec::new(),
            spri_cache: HashMap::new(),
            groups: HashMap::new(),
            detached_groups: Vec::new(),
            next_chain_id: 0,
            detached_standalone_lights: Vec::new(),
            last_tick: None,
            atlas: None,
            dirty: false,
            instances_buf: DynamicBillboardBuffer::default(),
            scratch_instances: Vec::new(),
            scratch_active_keys: std::collections::HashSet::new(),
        }
    }

    pub(super) fn reset(&mut self) {
        self.groups.clear();
        self.detached_groups.clear();
        self.detached_standalone_lights.clear();
        self.last_tick = None;
    }

    pub(super) fn ensure_spri(&mut self, archive: &TagArchive, spri_id: FourCC) {
        if !self.spri_cache.contains_key(&spri_id) {
            let prev_len = self.images.len();
            let loaded =
                load_spri_into_atlas(archive, spri_id, &mut self.images, &mut self.offsets);
            if self.images.len() != prev_len {
                self.dirty = true;
            }
            self.spri_cache.insert(spri_id, loaded);
        }
    }

    pub(super) fn flush_atlas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &BillboardRenderer,
    ) {
        if !self.dirty || self.images.is_empty() {
            return;
        }
        let next_atlas = match self.atlas.as_ref() {
            Some(old) => grow_atlas_from_images_with_offsets(
                device,
                queue,
                &billboard_renderer.texture_bind_group_layout,
                old,
                &self.images,
                &self.offsets,
            ),
            None => create_atlas_from_images_with_offsets(
                device,
                queue,
                &billboard_renderer.texture_bind_group_layout,
                &self.images,
                &self.offsets,
            ),
        };
        self.atlas = Some(next_atlas);
        self.dirty = false;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_detached(
        &mut self,
        archive: &TagArchive,
        mesh: &mandrake_tag::mesh::MeshTag,
        world_pos: [f32; 3],
        facing: u16,
        chain: &LpgrChainInfo,
        owner_color: Option<[u8; 3]>,
        seed_base: u32,
        start_fade_out: bool,
        target_bounds: Option<LpgrTargetBounds>,
    ) {
        let origin_fixed = lpgr_world_to_fixed(mesh, world_pos);
        let chain_id = self.next_chain_id;
        self.next_chain_id = self.next_chain_id.wrapping_add(1);
        for (chain_idx, desc) in chain.sprites.iter().copied().enumerate() {
            self.ensure_spri(archive, desc.sprite_tag);
            let spri_def = self
                .spri_cache
                .get(&desc.sprite_tag)
                .and_then(Option::as_ref)
                .map(|s| &s.def);
            let seed = seed_base
                .wrapping_mul(0x9e37_79b9)
                .wrapping_add((chain_idx as u32).wrapping_mul(0x85eb_ca6b))
                ^ 0x1339_0001;
            let mut group = LpgrGroup::new_with_target_bounds(
                desc.def,
                desc.phys,
                spri_def,
                origin_fixed,
                facing,
                owner_color,
                seed,
                target_bounds,
            );
            if start_fade_out {
                group.begin_fade_out();
            }
            let light_match = chain
                .lights
                .iter()
                .find(|l| l.sprite_idx == Some(chain_idx));
            self.detached_groups.push(DetachedLpgr {
                chain_id,
                chain_idx,
                world_pos,
                z_offset: light_match.map_or(chain.z_offset, |l| l.z_offset),
                phase: (seed_base as f32) * 0.73 + (chain_idx as f32) * 0.41,
                sprite_tag: desc.sprite_tag,
                group,
                loli_tag: light_match.map(|l| l.loli_tag),
            });
        }
        for (light_idx, light) in chain
            .lights
            .iter()
            .copied()
            .filter(|l| l.sprite_idx.is_none())
            .enumerate()
        {
            let (fade_in, fade_out) = tag_data(archive, b"loli", light.loli_tag)
                .and_then(|raw| LoliTag::from_bytes(&raw).ok())
                .map_or((3u32, 30u32), |loli| {
                    (
                        u32::from(loli.words[0]).max(1),
                        u32::from(loli.words[1]).max(1),
                    )
                });
            let life = u32::try_from(light.lifespan_ticks.max(0)).unwrap_or(0);
            let hold_ticks = life.saturating_sub(fade_in + fade_out).min(12);
            self.detached_standalone_lights.push(DetachedLight {
                world_pos,
                z_offset: light.z_offset,
                phase: (seed_base as f32) * 0.73 + (light_idx as f32) * 0.61,
                loli_tag: light.loli_tag,
                age_ticks: 0,
                fade_in_ticks: fade_in,
                hold_ticks,
                fade_out_ticks: fade_out,
            });
        }
    }

    pub(super) fn detached_lights(
        &self,
    ) -> impl Iterator<Item = ([f32; 3], f32, f32, FourCC, f32)> + '_ {
        let from_groups = self.detached_groups.iter().filter_map(|d| {
            if d.group.state == LpgrGroupState::Dead {
                return None;
            }
            let loli = d.loli_tag?;
            Some((d.world_pos, d.z_offset, d.phase, loli, d.group.group_fade))
        });
        let standalone = self.detached_standalone_lights.iter().filter_map(|l| {
            let scale = l.intensity_scale();
            (scale > 1e-4).then_some((l.world_pos, l.z_offset, l.phase, l.loli_tag, scale))
        });
        from_groups.chain(standalone)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &mut BillboardRenderer,
        archive: &TagArchive,
        mesh: &mandrake_tag::mesh::MeshTag,
        emitters: &[DynamicLpgrInput],
        extinguished: &mut std::collections::HashSet<DynamicLpgrKey>,
        camera_eye: [f32; 3],
        camera_target: [f32; 3],
        sim_tick: u32,
        render_alpha: f32,
    ) {
        if emitters.is_empty()
            && self.detached_groups.is_empty()
            && self.detached_standalone_lights.is_empty()
        {
            self.groups.clear();
            self.last_tick = Some(sim_tick);
            self.instances_buf.clear();
            return;
        }
        for inp in emitters {
            self.ensure_spri(archive, inp.desc.sprite_tag);
        }
        self.flush_atlas(device, queue, billboard_renderer);

        let dt = match self.last_tick {
            None => 0,
            Some(prev) if sim_tick < prev => {
                self.groups.clear();
                self.detached_groups.clear();
                self.detached_standalone_lights.clear();
                0
            }
            Some(prev) => (sim_tick - prev).min(15),
        };
        self.last_tick = Some(sim_tick);

        if dt > 0 {
            for light in &mut self.detached_standalone_lights {
                light.age_ticks = light.age_ticks.saturating_add(dt);
            }
            self.detached_standalone_lights
                .retain(DetachedLight::is_alive);
        }

        let Some(atlas) = self.atlas.as_ref() else {
            self.instances_buf.clear();
            return;
        };

        self.scratch_active_keys.clear();
        for (idx, inp) in emitters.iter().enumerate() {
            if extinguished.contains(&inp.key) {
                continue;
            }
            self.scratch_active_keys.insert(inp.key);
            let spri_def = self
                .spri_cache
                .get(&inp.desc.sprite_tag)
                .and_then(Option::as_ref)
                .map(|s| &s.def);
            let origin_fixed = lpgr_world_to_fixed(mesh, inp.world_pos);

            if let Some((_, group)) = self.groups.get_mut(&inp.key) {
                if dt > 0 {
                    group.move_origin(origin_fixed, 0);
                    for _ in 0..dt {
                        group.step_tick(spri_def, |fx, fy| surface_z_fixed(mesh, fx, fy));
                    }
                    if group.extinguished {
                        extinguished.insert(inp.key);
                    }
                }
            } else {
                let seed = lpgr_seed_from_phase(inp.phase, (inp.key.3 as u32) ^ (idx as u32));
                let mut group = LpgrGroup::new(
                    inp.desc.def,
                    inp.desc.phys,
                    spri_def,
                    origin_fixed,
                    0,
                    inp.owner_color,
                    seed,
                );
                group.prewarm(
                    spri_def,
                    |fx, fy| surface_z_fixed(mesh, fx, fy),
                    lpgr_prewarm_ticks(&inp.desc.def),
                );
                if group.extinguished {
                    extinguished.insert(inp.key);
                }
                self.groups.insert(inp.key, (inp.desc.sprite_tag, group));
            }
        }
        let active_keys = &self.scratch_active_keys;
        self.groups.retain(|k, _| active_keys.contains(k));

        if dt > 0 {
            for _ in 0..dt {
                let len = self.detached_groups.len();
                for i in 0..len {
                    let prev_state = self.detached_groups[i].group.state;
                    let sprite_tag = self.detached_groups[i].sprite_tag;
                    let spri_def = self
                        .spri_cache
                        .get(&sprite_tag)
                        .and_then(Option::as_ref)
                        .map(|s| &s.def);
                    self.detached_groups[i]
                        .group
                        .step_tick(spri_def, |fx, fy| surface_z_fixed(mesh, fx, fy));
                    let new_state = self.detached_groups[i].group.state;
                    if matches!(prev_state, LpgrGroupState::FadeIn | LpgrGroupState::Active)
                        && matches!(new_state, LpgrGroupState::FadeOut | LpgrGroupState::Dead)
                    {
                        let chain_id = self.detached_groups[i].chain_id;
                        let chain_idx = self.detached_groups[i].chain_idx;
                        for other in &mut self.detached_groups {
                            if other.chain_id == chain_id && other.chain_idx > chain_idx {
                                other.group.begin_fade_out();
                            }
                        }
                    }
                }
            }
            self.detached_groups
                .retain(|d| d.group.state != LpgrGroupState::Dead);
        }

        let cam_basis = camera_basis_from_eye_target(camera_eye, camera_target);
        self.scratch_instances.clear();
        for (spri_tag, group) in self.groups.values() {
            let Some(Some(spri)) = self.spri_cache.get(spri_tag) else {
                continue;
            };
            group.emit_billboards_oriented(
                &spri.def,
                |layer_idx| {
                    let frame_idx = spri.layer_frames.get(layer_idx).copied().flatten()?;
                    atlas.frames.get(frame_idx)
                },
                |fx, fy, fz| m3_fixed_f32_to_world(mesh, fx, fy, fz),
                Some(cam_basis),
                render_alpha,
                &mut self.scratch_instances,
            );
        }
        for detached in &self.detached_groups {
            let Some(Some(spri)) = self.spri_cache.get(&detached.sprite_tag) else {
                continue;
            };
            detached.group.emit_billboards_oriented(
                &spri.def,
                |layer_idx| {
                    let frame_idx = spri.layer_frames.get(layer_idx).copied().flatten()?;
                    atlas.frames.get(frame_idx)
                },
                |fx, fy, fz| m3_fixed_f32_to_world(mesh, fx, fy, fz),
                Some(cam_basis),
                render_alpha,
                &mut self.scratch_instances,
            );
        }
        sort_billboards_back_to_front(&mut self.scratch_instances, camera_eye);
        let _ = billboard_renderer;
        self.instances_buf
            .upload(device, queue, &self.scratch_instances);
    }
}

#[derive(Clone)]
pub(super) struct ProjectileSpriVariant {
    pub(super) img_idx: usize,
    pub(super) base_size: [f32; 2],
    pub(super) layer_img_indices: Vec<usize>,
    pub(super) layer_base_sizes: Vec<[f32; 2]>,
    pub(super) layer_anchors: Vec<[f32; 2]>,
    pub(super) colors: Vec<[f32; 4]>,
    pub(super) scales: Vec<f32>,
    pub(super) rotations_rad: Vec<f32>,
    pub(super) durations: Vec<u32>,
    pub(super) lifetime_ticks: u32,
    pub(super) loop_count: i32,
    pub(super) one_shot: bool,
    pub(super) timed_life: bool,
}

fn sample_spri_variant_at_ticks(
    variant: &ProjectileSpriVariant,
    age_f: f32,
    is_contrail: bool,
) -> Option<(usize, usize, f32)> {
    let nkf = variant.colors.len();
    if nkf == 0 {
        return None;
    }
    if is_contrail {
        if variant.timed_life && variant.loop_count > 0 && age_f >= variant.loop_count as f32 {
            return None;
        }
        let max_loops = if variant.one_shot {
            variant.loop_count.max(1) as f32
        } else {
            1.0
        };
        let total_life = (variant.lifetime_ticks.max(1) as f32) * max_loops;
        if age_f >= total_life {
            return None;
        }
    }
    let span = variant.lifetime_ticks.max(1) as f32;
    let mut rem = if variant.one_shot {
        age_f.min(span)
    } else {
        age_f.rem_euclid(span)
    };
    let mut kf = 0usize;
    let mut frac = 0.0f32;
    for i in 0..nkf {
        let d = variant.durations.get(i).copied().unwrap_or(1).max(1) as f32;
        if rem < d || i + 1 == nkf {
            kf = i;
            frac = (rem / d).clamp(0.0, 1.0);
            break;
        }
        rem -= d;
    }
    let next_kf = if kf + 1 < nkf {
        kf + 1
    } else if variant.one_shot {
        kf
    } else {
        0
    };
    Some((kf, next_kf, frac))
}

#[derive(Clone)]
pub(super) struct ProjectileSpriEntry {
    pub(super) variants: Vec<ProjectileSpriVariant>,
    pub(super) max_contrail_age: u32,
}

fn variant_max_contrail_age(v: &ProjectileSpriVariant) -> u32 {
    let max_loops = if v.one_shot {
        v.loop_count.max(1) as u32
    } else {
        1
    };
    let span = v.lifetime_ticks.max(1).saturating_mul(max_loops);
    if v.timed_life && v.loop_count > 0 {
        span.min(v.loop_count as u32)
    } else {
        span
    }
}

pub(super) struct ProjectilePendingSpri {
    pub(super) pos: [f32; 3],
    pub(super) img_idx: usize,
    pub(super) size: [f32; 2],
    pub(super) anchor: [f32; 2],
    pub(super) rot_rad: f32,
    pub(super) tint: [f32; 4],
}

pub(super) struct M3ProjectileSprites {
    pub(super) images: Vec<image::RgbaImage>,
    pub(super) offsets: Vec<(i16, i16)>,
    pub(super) spri_entries: HashMap<FourCC, Option<ProjectileSpriEntry>>,
    pub(super) proj_birth_ticks: HashMap<usize, (FourCC, u32)>,
    pub(super) scratch_seen_projs: std::collections::HashSet<usize>,
    pub(super) last_tick: Option<u32>,
    pub(super) atlas: Option<TextureAtlas>,
    pub(super) dirty: bool,
    pub(super) instances_buf: DynamicBillboardBuffer,
    pub(super) scratch_pending: Vec<ProjectilePendingSpri>,
    pub(super) scratch_instances: Vec<BillboardInstance>,
}

impl M3ProjectileSprites {
    pub(super) fn new() -> Self {
        Self {
            images: Vec::new(),
            offsets: Vec::new(),
            spri_entries: HashMap::new(),
            proj_birth_ticks: HashMap::new(),
            scratch_seen_projs: std::collections::HashSet::new(),
            last_tick: None,
            atlas: None,
            dirty: false,
            instances_buf: DynamicBillboardBuffer::default(),
            scratch_pending: Vec::new(),
            scratch_instances: Vec::new(),
        }
    }

    pub(super) fn flush_atlas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &BillboardRenderer,
    ) {
        if !self.dirty || self.images.is_empty() {
            return;
        }
        let next_atlas = match self.atlas.as_ref() {
            Some(old) => grow_atlas_from_images_with_offsets(
                device,
                queue,
                &billboard_renderer.texture_bind_group_layout,
                old,
                &self.images,
                &self.offsets,
            ),
            None => create_atlas_from_images_with_offsets(
                device,
                queue,
                &billboard_renderer.texture_bind_group_layout,
                &self.images,
                &self.offsets,
            ),
        };
        self.atlas = Some(next_atlas);
        self.dirty = false;
    }

    pub(super) fn ensure_spri(
        &mut self,
        archive: &TagArchive,
        spri_id: FourCC,
    ) -> Option<&ProjectileSpriEntry> {
        if !self.spri_entries.contains_key(&spri_id) {
            let loaded = tag_data(archive, b"spri", spri_id)
                .and_then(|raw| SpriDef::from_bytes(&raw))
                .and_then(|spri| {
                    let mut layer_entries = Vec::with_capacity(spri.layers.len());
                    for layer in &spri.layers {
                        let loaded_layer = layer.texture_stack.and_then(|txst_bytes| {
                            let txst_id = FourCC::new(txst_bytes);
                            let (w, h, rgba) = decode_txst_m3_spri_rgba_at(
                                archive,
                                txst_id,
                                layer.stack_index as usize,
                                layer.texture_index as usize,
                            )?;
                            let img = image::RgbaImage::from_raw(w, h, rgba)?;
                            let bw = layer.base_size[0].clamp(0.08, 4.0);
                            let bh = layer.base_size[1].clamp(0.08, 4.0);
                            let idx = self.images.len();
                            self.images.push(img);
                            self.offsets.push(((w / 2) as i16, (h / 2) as i16));
                            self.dirty = true;
                            Some((idx, [bw, bh], layer.anchor))
                        });
                        layer_entries.push(loaded_layer);
                    }

                    let first_valid = layer_entries.iter().flatten().next().copied();
                    let mut variants = Vec::new();
                    for anim in &spri.anims {
                        let first_layer_idx = anim.layer_indices.first().copied().unwrap_or(0);
                        let Some((img_idx, base_size, fallback_anchor)) = layer_entries
                            .get(first_layer_idx)
                            .and_then(Option::as_ref)
                            .copied()
                            .or(first_valid)
                        else {
                            continue;
                        };
                        let mut layer_img_indices = Vec::with_capacity(anim.layer_indices.len());
                        let mut layer_base_sizes = Vec::with_capacity(anim.layer_indices.len());
                        let mut layer_anchors = Vec::with_capacity(anim.layer_indices.len());
                        for &li in &anim.layer_indices {
                            let (l_idx, l_sz, l_anc) = layer_entries
                                .get(li)
                                .and_then(Option::as_ref)
                                .copied()
                                .unwrap_or((img_idx, base_size, fallback_anchor));
                            layer_img_indices.push(l_idx);
                            layer_base_sizes.push(l_sz);
                            layer_anchors.push(l_anc);
                        }
                        let durations: Vec<u32> =
                            anim.durations.iter().map(|&d| d.max(0) as u32).collect();
                        let dur_sum: u32 =
                            durations.iter().copied().fold(0u32, u32::saturating_add);
                        let lifetime_ticks = if dur_sum > 0 { dur_sum } else { 12 };
                        variants.push(ProjectileSpriVariant {
                            img_idx,
                            base_size,
                            layer_img_indices,
                            layer_base_sizes,
                            layer_anchors,
                            colors: anim.colors.clone(),
                            scales: anim.scales.clone(),
                            rotations_rad: anim.rotations_rad.clone(),
                            durations,
                            lifetime_ticks,
                            loop_count: anim.loop_count,
                            one_shot: (anim.flags & 2) != 0,
                            timed_life: (anim.flags & 4) != 0,
                        });
                    }
                    if variants.is_empty()
                        && let Some((img_idx, base_size, anchor)) = first_valid
                    {
                        variants.push(ProjectileSpriVariant {
                            img_idx,
                            base_size,
                            layer_img_indices: vec![img_idx],
                            layer_base_sizes: vec![base_size],
                            layer_anchors: vec![anchor],
                            colors: vec![[1.0, 1.0, 1.0, 1.0]],
                            scales: vec![1.0],
                            rotations_rad: vec![0.0],
                            durations: vec![12],
                            lifetime_ticks: 12,
                            loop_count: 1,
                            one_shot: false,
                            timed_life: false,
                        });
                    }
                    if variants.is_empty() {
                        None
                    } else {
                        let max_contrail_age = variants
                            .iter()
                            .map(variant_max_contrail_age)
                            .max()
                            .unwrap_or(0);
                        Some(ProjectileSpriEntry {
                            variants,
                            max_contrail_age,
                        })
                    }
                });
            self.spri_entries.insert(spri_id, loaded);
        }
        self.spri_entries.get(&spri_id).and_then(Option::as_ref)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &mut BillboardRenderer,
        map: &M3Map,
        snapshot: &M3SimSnapshot,
        prev_snapshot: Option<&M3SimSnapshot>,
        prev_proj_lookup: &HashMap<usize, usize>,
        alpha: f32,
        camera_eye: [f32; 3],
        camera_target: [f32; 3],
        cull_radius_sq: f32,
        camera_frustum: Option<&super::scene::Frustum>,
    ) {
        let mut pending = std::mem::take(&mut self.scratch_pending);
        pending.clear();
        let sim_tick = snapshot.tick;
        let rewound = self.last_tick.is_some_and(|prev| sim_tick < prev);
        if rewound {
            self.proj_birth_ticks.clear();
        }
        let tick_changed = self.last_tick != Some(sim_tick);
        self.last_tick = Some(sim_tick);
        let alpha_clamped = alpha.clamp(0.0, 1.0);

        let mut last_tag_max_age: Option<(FourCC, u32)> = None;
        for ev in &snapshot.sprite_contrails {
            let age = sim_tick.saturating_sub(ev.tick);
            if let Some((prev_tag, max_age)) = last_tag_max_age
                && prev_tag == ev.spri_tag
                && age >= max_age
            {
                continue;
            }
            let world_pos = m3_fixed_to_world(&map.mesh.mesh, ev.x, ev.y, ev.z);
            let dx = world_pos[0] - camera_target[0];
            let dz = world_pos[2] - camera_target[2];
            if dx * dx + dz * dz > cull_radius_sq {
                continue;
            }
            if let Some(frustum) = camera_frustum
                && !frustum.intersects_sphere(world_pos, 4.0)
            {
                continue;
            }
            let Some(entry) = self.ensure_spri(&map.archive, ev.spri_tag) else {
                last_tag_max_age = Some((ev.spri_tag, 0));
                continue;
            };
            last_tag_max_age = Some((ev.spri_tag, entry.max_contrail_age));
            if age >= entry.max_contrail_age {
                continue;
            }
            let hash = (ev.tick as usize).wrapping_mul(2_654_435_761)
                ^ (ev.x as usize).wrapping_mul(224_682_251)
                ^ (ev.y as usize).wrapping_mul(3_266_489_917);
            let variant = &entry.variants[hash % entry.variants.len()];
            let age_f = age as f32 + alpha_clamped;
            let Some((i0, i1, frac)) = sample_spri_variant_at_ticks(variant, age_f, true) else {
                continue;
            };
            let s0 = variant.scales.get(i0).copied().unwrap_or(1.0);
            let s1 = variant.scales.get(i1).copied().unwrap_or(s0);
            let kf_scale = s0 + (s1 - s0) * frac;
            if kf_scale <= 1e-4 {
                continue;
            }
            let c0 = variant.colors[i0];
            let c1 = variant.colors[i1];
            let tint = [
                (c0[0] + (c1[0] - c0[0]) * frac).clamp(0.0, 1.0),
                (c0[1] + (c1[1] - c0[1]) * frac).clamp(0.0, 1.0),
                (c0[2] + (c1[2] - c0[2]) * frac).clamp(0.0, 1.0),
                (c0[3] + (c1[3] - c0[3]) * frac).clamp(0.0, 1.0),
            ];
            if tint[3] <= 0.01 && tint[0] <= 0.01 && tint[1] <= 0.01 && tint[2] <= 0.01 {
                continue;
            }
            let img_idx = variant
                .layer_img_indices
                .get(i0)
                .copied()
                .unwrap_or(variant.img_idx);
            let base_size = variant
                .layer_base_sizes
                .get(i0)
                .copied()
                .unwrap_or(variant.base_size);
            let anchor = variant.layer_anchors.get(i0).copied().unwrap_or([0.5, 0.5]);
            let r0 = variant.rotations_rad.get(i0).copied().unwrap_or(0.0);
            let r1 = variant.rotations_rad.get(i1).copied().unwrap_or(r0);
            let rot_rad = -(r0 + (r1 - r0) * frac).rem_euclid(std::f32::consts::TAU);
            pending.push(ProjectilePendingSpri {
                pos: world_pos,
                img_idx,
                size: [base_size[0] * kf_scale, base_size[1] * kf_scale],
                anchor,
                rot_rad,
                tint,
            });
        }

        if tick_changed {
            self.scratch_seen_projs.clear();
        }
        for (proj_idx, p) in snapshot.projectiles.iter().enumerate() {
            if p.skmd_tag.is_some() {
                continue;
            }
            let Some(spri_id) = p.spri_tag else {
                continue;
            };
            if tick_changed {
                self.scratch_seen_projs.insert(p.object_index);
            }
            let birth_tick = match self.proj_birth_ticks.get(&p.object_index).copied() {
                Some((tag, bt)) if tag == p.proj_tag => bt,
                _ => {
                    self.proj_birth_ticks
                        .insert(p.object_index, (p.proj_tag, sim_tick));
                    sim_tick
                }
            };
            let prev_p = prev_snapshot.and_then(|ps| {
                let &pi = prev_proj_lookup.get(&p.object_index)?;
                ps.projectiles.get(pi).filter(|pp| {
                    pp.proj_tag == p.proj_tag && pp.object_generation == p.object_generation
                })
            });
            let (world_pos, _) = interpolate_fixed_pos(
                &map.mesh.mesh,
                prev_p.map(|pp| (pp.x, pp.y, pp.z)),
                (p.x, p.y, p.z),
                alpha,
            );
            let dx = world_pos[0] - camera_target[0];
            let dz = world_pos[2] - camera_target[2];
            if dx * dx + dz * dz > cull_radius_sq {
                continue;
            }
            let scale = if p.scale > 0 {
                f32::from(p.scale) / 256.0
            } else {
                1.0
            };
            if let Some(frustum) = camera_frustum
                && !frustum.intersects_sphere(world_pos, 4.0 * scale.max(1.0))
            {
                continue;
            }
            let Some(entry) = self.ensure_spri(&map.archive, spri_id) else {
                continue;
            };
            let variant = &entry.variants[proj_idx % entry.variants.len()];
            let age_f = sim_tick.saturating_sub(birth_tick) as f32 + alpha_clamped;
            let Some((i0, i1, frac)) = sample_spri_variant_at_ticks(variant, age_f, false) else {
                continue;
            };
            let s0 = variant.scales.get(i0).copied().unwrap_or(1.0);
            let s1 = variant.scales.get(i1).copied().unwrap_or(s0);
            let kf_scale = (s0 + (s1 - s0) * frac).max(0.0);
            if kf_scale <= 1e-4 {
                continue;
            }
            let c0 = variant.colors[i0];
            let c1 = variant.colors[i1];
            let tint = [
                (c0[0] + (c1[0] - c0[0]) * frac).clamp(0.0, 1.0),
                (c0[1] + (c1[1] - c0[1]) * frac).clamp(0.0, 1.0),
                (c0[2] + (c1[2] - c0[2]) * frac).clamp(0.0, 1.0),
                (c0[3] + (c1[3] - c0[3]) * frac).clamp(0.0, 1.0),
            ];
            let img_idx = variant
                .layer_img_indices
                .get(i0)
                .copied()
                .unwrap_or(variant.img_idx);
            let base_size = variant
                .layer_base_sizes
                .get(i0)
                .copied()
                .unwrap_or(variant.base_size);
            let anchor = variant.layer_anchors.get(i0).copied().unwrap_or([0.5, 0.5]);
            let r0 = variant.rotations_rad.get(i0).copied().unwrap_or(0.0);
            let r1 = variant.rotations_rad.get(i1).copied().unwrap_or(r0);
            let rot_rad = -(r0 + (r1 - r0) * frac).rem_euclid(std::f32::consts::TAU);
            pending.push(ProjectilePendingSpri {
                pos: world_pos,
                img_idx,
                size: [
                    base_size[0] * kf_scale * scale,
                    base_size[1] * kf_scale * scale,
                ],
                anchor,
                rot_rad,
                tint,
            });
        }
        if tick_changed {
            let seen = &self.scratch_seen_projs;
            self.proj_birth_ticks.retain(|k, _| seen.contains(k));
        }

        self.flush_atlas(device, queue, billboard_renderer);
        let Some(atlas) = self.atlas.as_ref() else {
            self.scratch_pending = pending;
            self.instances_buf.clear();
            return;
        };
        self.scratch_instances.clear();
        for item in pending.drain(..) {
            if let Some(frame) = atlas.frames.get(item.img_idx) {
                self.scratch_instances.push(
                    BillboardInstance {
                        position: item.pos,
                        flags: M3_BILLBOARD_FLAG_PREMULT_ADDITIVE,
                        size: item.size,
                        uv_min: frame.uv_min,
                        uv_max: frame.uv_max,
                        tint: item.tint,
                        anchor: item.anchor,
                        media: [item.rot_rad, 0.0, 0.0, 0.0],
                        shade_kpqr: [1.0, 0.0, 0.0, 0.0],
                        shade_xyz: [0.0; 4],
                    }
                    .with_layer(frame.layer)
                    .with_atlas_shard(frame.shard),
                );
            }
        }
        sort_billboards_back_to_front(&mut self.scratch_instances, camera_eye);
        self.scratch_pending = pending;
        let _ = billboard_renderer;
        self.instances_buf
            .upload(device, queue, &self.scratch_instances);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(super) enum M3GroundMarkerKind {
    Destination = 0,
    Waypoint = 1,
    Attack = 2,
    Impassable = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct M3TimedGroundMarker {
    pub(super) kind: M3GroundMarkerKind,
    pub(super) fixed_xy: [i32; 2],
    pub(super) start_tick: u32,
}

#[derive(Debug, Default)]
pub(super) struct M3GroundMarkers {
    pub(super) timed: Vec<M3TimedGroundMarker>,
    pub(super) preview: Vec<(M3GroundMarkerKind, [i32; 2])>,
}

impl M3GroundMarkers {
    pub(super) fn spawn_timed(
        &mut self,
        kind: M3GroundMarkerKind,
        fixed_xy: [i32; 2],
        now_tick: u32,
    ) {
        if self.timed.len() >= M3_MAX_GROUND_MARKERS {
            self.timed.remove(0);
        }
        self.timed.push(M3TimedGroundMarker {
            kind,
            fixed_xy,
            start_tick: now_tick,
        });
    }

    pub(super) fn clear_timed(&mut self) {
        self.timed.clear();
    }

    pub(super) fn set_preview(&mut self, markers: Vec<(M3GroundMarkerKind, [i32; 2])>) {
        self.preview = markers;
    }

    pub(super) fn clear_preview(&mut self) {
        self.preview.clear();
    }

    pub(super) fn prune_expired(&mut self, now_tick: u32) {
        self.timed
            .retain(|m| now_tick.saturating_sub(m.start_tick) <= M3_GROUND_MARKER_LIFETIME_TICKS);
    }

    pub(super) fn fill_active_markers(&self, now_tick: u32, out: &mut Vec<M3GroundMarkerDraw>) {
        out.clear();
        for &(kind, fixed_xy) in &self.preview {
            out.push(M3GroundMarkerDraw {
                layer: kind as u32,
                fixed_xy,
                alpha: 1.0,
            });
        }
        for m in &self.timed {
            let elapsed = now_tick.saturating_sub(m.start_tick);
            if elapsed > M3_GROUND_MARKER_LIFETIME_TICKS {
                continue;
            }
            let alpha = (1.0 - elapsed as f32 / (M3_GROUND_MARKER_LIFETIME_TICKS + 1) as f32)
                .clamp(0.0, 1.0);
            out.push(M3GroundMarkerDraw {
                layer: m.kind as u32,
                fixed_xy: m.fixed_xy,
                alpha,
            });
        }
    }
}

pub(super) fn m3_terrain_type_at(
    mesh: &mandrake_tag::mesh::MeshTag,
    x: i32,
    y: i32,
) -> Option<usize> {
    let col = x >> 9;
    let row = y >> 9;
    if col < 0 || row < 0 || col >= i32::from(mesh.cell_width) || row >= i32::from(mesh.cell_height)
    {
        return None;
    }
    let idx = row as usize * usize::from(mesh.cell_width) + col as usize;
    if idx >= mesh.cells.len() {
        return None;
    }
    Some(mandrake_m3_sim::monsters::get_mesh_terrain_type(mesh, x, y))
}

pub(super) fn m3_marker_kind_for_slot(
    mesh: &mandrake_tag::mesh::MeshTag,
    x: i32,
    y: i32,
    impassable_mask: u16,
    default_kind: M3GroundMarkerKind,
) -> M3GroundMarkerKind {
    match m3_terrain_type_at(mesh, x, y) {
        Some(terrain) if terrain < 16 && (impassable_mask & (1u16 << terrain)) == 0 => default_kind,
        _ => M3GroundMarkerKind::Impassable,
    }
}

#[derive(Clone, Copy)]
pub(super) struct CachedLightningDef {
    pub(super) def: M3LightningDef,
    pub(super) body_slot: Option<M3LightningTextureSlot>,
    pub(super) branch_slot: Option<M3LightningTextureSlot>,
}

pub(super) struct M3LightningSystem {
    pub(super) renderer: M3LightningRenderer,
    pub(super) defs: HashMap<FourCC, CachedLightningDef>,
    pub(super) scratch_draws: Vec<M3LightningBoltDraw>,
    pub(super) rng: LocalRng,
}

impl M3LightningSystem {
    pub(super) fn new(
        archive: &TagArchive,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene_bind_group_layout: &wgpu::BindGroupLayout,
        config: &RenderPipelineConfig,
    ) -> Option<Self> {
        let mut defs = HashMap::new();
        let mut slot_cache: HashMap<(FourCC, usize), M3LightningTextureSlot> = HashMap::new();
        let mut layers: Vec<(u32, u32, Vec<u8>)> = Vec::new();
        let mut txst_cache: HashMap<FourCC, Option<TxstTag>> = HashMap::new();

        let mut resolve_slot = |txst_id: FourCC,
                                stack_index: i16|
         -> Option<M3LightningTextureSlot> {
            let stack_idx = usize::try_from(stack_index).ok()?;
            if let Some(&slot) = slot_cache.get(&(txst_id, stack_idx)) {
                return Some(slot);
            }
            let txst = txst_cache
                .entry(txst_id)
                .or_insert_with(|| {
                    tag_data(archive, b"txst", txst_id).and_then(|d| TxstTag::from_bytes(&d).ok())
                })
                .as_ref()?;
            let stack = txst.stacks.get(stack_idx)?;
            let tex = stack.textures.first()?;
            let rgba = tex.decode_rgba().ok()?;
            let w = u32::from(tex.width);
            let h = u32::from(tex.height);
            let layer = u32::try_from(layers.len()).ok()?;
            layers.push((w, h, rgba));
            let slot = M3LightningTextureSlot {
                layer,
                aspect_shift: M3LightningTextureSlot::aspect_shift_for_dims(w, h),
            };
            slot_cache.insert((txst_id, stack_idx), slot);
            Some(slot)
        };

        for entry in archive.find_tags_by_type(FourCC(*b"ligh")) {
            let Ok(raw) = archive.get_tag_data(entry) else {
                continue;
            };
            let Some(def) = M3LightningDef::from_bytes(&raw) else {
                continue;
            };
            let txst_id = FourCC::new(def.txst_tag);
            let body_slot = resolve_slot(txst_id, def.body_stack_index);
            let branch_slot = resolve_slot(txst_id, def.branch_stack_index);
            if body_slot.is_none() && branch_slot.is_none() {
                continue;
            }
            defs.insert(
                entry.tag_id,
                CachedLightningDef {
                    def,
                    body_slot,
                    branch_slot,
                },
            );
        }

        if defs.is_empty() || layers.is_empty() {
            return None;
        }
        let renderer =
            M3LightningRenderer::new(device, queue, scene_bind_group_layout, config, &layers)?;
        Some(Self {
            renderer,
            defs,
            scratch_draws: Vec::new(),
            rng: LocalRng::new(0x4c49_4748),
        })
    }

    pub(super) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &mandrake_tag::mesh::MeshTag,
        bolts: &[M3LightningSnapshot],
        camera_pos: [f32; 3],
    ) {
        if bolts.is_empty() {
            self.renderer.clear();
            return;
        }
        self.scratch_draws.clear();
        for bolt in bolts {
            let Some(&cached) = self.defs.get(&bolt.ligh_tag) else {
                continue;
            };
            self.scratch_draws.push(M3LightningBoltDraw {
                def: cached.def,
                body_slot: cached.body_slot,
                branch_slot: cached.branch_slot,
                origin: bolt.origin,
                dest: bolt.dest,
                cp1: bolt.cp1,
                cp2: bolt.cp2,
                age: bolt.age,
                state_ticks: bolt.state_ticks,
                state: bolt.state,
                segments: bolt.segments,
            });
        }
        if self.scratch_draws.is_empty() {
            self.renderer.clear();
            return;
        }
        self.renderer.update(
            device,
            queue,
            (mesh.cell_width, mesh.cell_height),
            &self.scratch_draws,
            camera_pos,
            &mut self.rng,
        );
    }

    pub(super) fn clear(&mut self) {
        self.renderer.clear();
    }

    pub(super) fn has_vertices(&self) -> bool {
        self.renderer.has_vertices()
    }
}

const MONSTER_FLAG_AIRBORNE_MASK: u32 = 0x0c;
const DEFAULT_FOOTPRINT_RADIUS_FIXED: i32 = 128;

#[derive(Clone, Copy, Debug)]
struct MonsterFootprintProps {
    grounded: bool,
    radius_fixed: i32,
}

#[derive(Clone, Copy, Debug)]
struct MonsterFootprintTrack {
    last_x: i32,
    last_y: i32,
    accum_dist: i32,
    left_foot: bool,
    last_seen_tick: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FootprintStamp {
    pub(super) fixed_x: i32,
    pub(super) fixed_y: i32,
    pub(super) intensity: u8,
}

pub(super) struct M3FootprintTracker {
    mons_cache: HashMap<FourCC, MonsterFootprintProps>,
    tracks: HashMap<usize, MonsterFootprintTrack>,
    last_tick: Option<u32>,
    rng: LocalRng,
}

impl Default for M3FootprintTracker {
    fn default() -> Self {
        Self {
            mons_cache: HashMap::new(),
            tracks: HashMap::new(),
            last_tick: None,
            rng: LocalRng::new(0x4650_524e),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FootprintAdvance {
    pub(super) stepped: bool,
    pub(super) rewound: bool,
}

impl M3FootprintTracker {
    fn monster_props(&mut self, archive: &TagArchive, mons_tag: FourCC) -> MonsterFootprintProps {
        *self.mons_cache.entry(mons_tag).or_insert_with(|| {
            let Some(raw) = tag_data(archive, b"mons", mons_tag) else {
                return MonsterFootprintProps {
                    grounded: true,
                    radius_fixed: DEFAULT_FOOTPRINT_RADIUS_FIXED,
                };
            };
            let Ok(mons) = mandrake_tag::m3::M3MonsterVisuals::from_bytes(&raw) else {
                return MonsterFootprintProps {
                    grounded: true,
                    radius_fixed: DEFAULT_FOOTPRINT_RADIUS_FIXED,
                };
            };
            let grounded = (mons.flags & MONSTER_FLAG_AIRBORNE_MASK) == 0;
            MonsterFootprintProps {
                grounded,
                radius_fixed: DEFAULT_FOOTPRINT_RADIUS_FIXED,
            }
        })
    }

    pub(super) fn advance(
        &mut self,
        archive: &TagArchive,
        snap: &M3SimSnapshot,
        out: &mut Vec<FootprintStamp>,
    ) -> FootprintAdvance {
        out.clear();
        let rewound = self.last_tick.is_some_and(|prev| snap.tick < prev);
        if rewound {
            self.tracks.clear();
            self.last_tick = None;
        }
        if self.last_tick == Some(snap.tick) {
            return FootprintAdvance {
                stepped: false,
                rewound: false,
            };
        }
        self.last_tick = Some(snap.tick);

        for m in &snap.monsters {
            if !m.alive || !m.active || m.submerged {
                self.tracks.remove(&m.monster_index);
                continue;
            }
            let props = self.monster_props(archive, m.mons_tag);
            if !props.grounded {
                continue;
            }
            let radius = if m.scale > 0 {
                (props.radius_fixed * i32::from(m.scale)) >> 8
            } else {
                props.radius_fixed
            }
            .max(48);

            let Some(track) = self.tracks.get_mut(&m.monster_index) else {
                self.tracks.insert(
                    m.monster_index,
                    MonsterFootprintTrack {
                        last_x: m.x,
                        last_y: m.y,
                        accum_dist: 0,
                        left_foot: (m.monster_index & 1) != 0,
                        last_seen_tick: snap.tick,
                    },
                );
                continue;
            };

            let dx = m.x.saturating_sub(track.last_x);
            let dy = m.y.saturating_sub(track.last_y);
            track.last_x = m.x;
            track.last_y = m.y;
            track.last_seen_tick = snap.tick;

            if dx == 0 && dy == 0 {
                continue;
            }
            let step = (dx as f32).hypot(dy as f32).round() as i32;
            if step > 1024 {
                track.accum_dist = 0;
                continue;
            }

            track.accum_dist = track.accum_dist.saturating_add(step);
            let stride = ((radius * 3) / 2).clamp(128, 256);
            let lateral = (radius / 2).clamp(32, 192) as f32;

            while track.accum_dist >= stride {
                track.accum_dist -= stride;
                track.left_foot = !track.left_foot;
                let side_angle =
                    m.facing
                        .wrapping_add(if track.left_foot { 0x4000 } else { 0xc000 });
                let radians = (f32::from(side_angle) / 65536.0) * std::f32::consts::TAU;
                let fx = m.x.saturating_add((radians.cos() * lateral).round() as i32);
                let fy = m.y.saturating_add((radians.sin() * lateral).round() as i32);
                let jitter = (self.rng.next_u16() & 15) as u8;
                out.push(FootprintStamp {
                    fixed_x: fx,
                    fixed_y: fy,
                    intensity: 80u8.saturating_add(jitter),
                });
            }
        }

        if (snap.tick & 63) == 0 {
            self.tracks.retain(|_, t| t.last_seen_tick == snap.tick);
        }

        FootprintAdvance {
            stepped: true,
            rewound,
        }
    }
}

#[cfg(test)]
mod tests {

    use super::super::effects::*;

    #[test]
    fn lpgr_water_extinguish_is_permanent_and_respects_flags() {
        let mut cells = Vec::new();
        for _row in 0..4 {
            for col in 0..4 {
                let is_water = col >= 2;
                cells.push(mandrake_tag::mesh::Myth2Cell {
                    physical_height: if is_water { 0 } else { 512 },
                    media_height: if is_water { 512 } else { 0 },
                    flags: if is_water { 0x0800 } else { 0 },
                    ..Default::default()
                });
            }
        }
        let mesh = mandrake_tag::mesh::MeshTag {
            mesh_id: FourCC(*b"test"),
            landscape_tag: FourCC([0; 4]),
            media_tag: FourCC([0; 4]),
            submesh_w: 1,
            submesh_h: 1,
            cell_width: 4,
            cell_height: 4,
            total_cells: 16,
            mesh_offset: 0,
            mesh_size: 0,
            cells,
            palette_count: 0,
            palette_offset: 0,
            marker_count: 0,
            marker_offset: 0,
            palettes: Vec::new(),
            markers: Vec::new(),
            string_list_tag: None,
            overhead_tag: None,
            pregame_story_tag: None,
            postgame_tag: None,
            next_mesh_id: None,
            landscape_shading: Default::default(),
            reverb: None,
        };

        let torch_chain = LpgrChainInfo {
            sprites: Vec::new(),
            lights: vec![LpgrChainLight {
                sprite_idx: Some(0),
                loli_tag: FourCC(*b"02tl"),
                z_offset: -31.0 / 512.0,
                lifespan_ticks: 0,
            }],
            z_offset: -31.0 / 512.0,
            dies_below_surface: true,
            dies_when_empty: true,
        };
        let mut extinguished = std::collections::HashSet::new();
        let owner = DynamicEffectOwner::Monster(42);
        let tag = FourCC(*b"02tf");

        let dry_pos = m3_fixed_to_world(&mesh, 256, 768, 768);
        assert!(
            !lpgr_is_extinguished(
                &mesh,
                &mut extinguished,
                owner,
                tag,
                0,
                dry_pos,
                &torch_chain
            ),
            "torch held above dry ground must stay lit"
        );
        assert!(extinguished.is_empty());

        let wet_pos = m3_fixed_to_world(&mesh, 3 * 512, 768, 400);
        assert!(
            lpgr_is_extinguished(
                &mesh,
                &mut extinguished,
                owner,
                tag,
                0,
                wet_pos,
                &torch_chain
            ),
            "torch dipping below water surface must extinguish"
        );
        assert!(extinguished.contains(&(owner, tag, 0)));

        assert!(
            lpgr_is_extinguished(
                &mesh,
                &mut extinguished,
                owner,
                tag,
                0,
                dry_pos,
                &torch_chain
            ),
            "extinguished torch must stay permanently out after returning to dry land"
        );

        let non_extinguishing = LpgrChainInfo {
            dies_below_surface: false,
            dies_when_empty: false,
            ..torch_chain
        };
        assert!(
            !lpgr_is_extinguished(
                &mesh,
                &mut extinguished,
                DynamicEffectOwner::Monster(99),
                tag,
                0,
                wet_pos,
                &non_extinguishing
            ),
            "lpgr without dies_below_surface must remain lit"
        );
    }

    #[test]
    fn grsp_keyframe_sampling_interpolates_color_and_scale() {
        let colors = [[0.15, 0.25, 0.0, 0.0], [0.0, 0.25, 0.1, 0.0]];
        let scales = [0.75, 1.25];

        let (c0, s0) = sample_grsp_keyframe(&colors, &scales, 0.0);
        assert_eq!(c0, [0.15, 0.25, 0.0, 0.0]);
        assert!((s0 - 0.75).abs() < 1e-5);

        let (cmid, smid) = sample_grsp_keyframe(&colors, &scales, 0.25);
        assert!((cmid[0] - 0.075).abs() < 1e-5);
        assert!((cmid[1] - 0.25).abs() < 1e-5);
        assert!((cmid[2] - 0.05).abs() < 1e-5);
        assert_eq!(cmid[3], 0.0);
        assert!((smid - 1.0).abs() < 1e-5);

        let (def_c, def_s) = sample_grsp_keyframe(&[], &[], 0.5);
        assert_eq!(def_c, [1.0; 4]);
        assert_eq!(def_s, 1.0);
    }

    #[test]
    fn weather_density_and_count_apply_mult_and_clock() {
        assert_eq!(effective_weather_density(None, 0x100), 0xffff);
        assert_eq!(effective_weather_density(Some(0x8000), 0x100), 0x8000);
        assert_eq!(effective_weather_density(None, 0x080), 0x7fff);
        assert_eq!(effective_weather_density(None, 0), 0);
        assert_eq!(effective_weather_density(Some(0x8000), 0x200), 0xffff);

        assert_eq!(target_weather_count(600, 0xffff), 599);
        assert_eq!(target_weather_count(600, 0x8000), 300);
        assert_eq!(target_weather_count(600, 0), 0);
    }

    #[test]
    fn cell_has_open_water_requires_media_flags_and_surface_above_terrain() {
        let mut cell = mandrake_tag::Myth2Cell {
            physical_height: -1248,
            media_height: -1152,
            flags: 0x0066,
            ..Default::default()
        };
        assert!(!cell_has_open_water(&cell));

        cell.flags = 0x0800;
        assert!(cell_has_open_water(&cell));

        cell.flags = 0x1000;
        assert!(cell_has_open_water(&cell));

        cell.flags = 0x3800;
        assert!(cell_has_open_water(&cell));

        cell.flags = 0x4800;
        assert!(!cell_has_open_water(&cell));

        cell.flags = 0x3800;
        cell.media_height = cell.physical_height;
        assert!(!cell_has_open_water(&cell));
    }

    #[test]
    fn weather_spatial_density_matches_engine_gradient() {
        let retail_02ra = [256, 13, 256, 256];
        let west =
            effective_weather_density_at(Some(0xffff), 0x100, retail_02ra, (256, 192), (16, 64));
        let east_cave =
            effective_weather_density_at(Some(0xffff), 0x100, retail_02ra, (256, 192), (220, 100));
        assert!(west > 58_000, "expected heavy marsh rain, got {west}");
        assert!(
            east_cave < 16_000,
            "expected strong east attenuation, got {east_cave}"
        );

        let half_y = [256, 256, 128, 128];
        let half = effective_weather_density_at(Some(0xffff), 0x100, half_y, (256, 192), (128, 96));
        assert_eq!(half, 0x7fff);

        let stopped = effective_weather_density_at(
            Some(0),
            0x100,
            [256, 256, 256, 256],
            (256, 192),
            (20, 64),
        );
        assert_eq!(stopped, 0);
    }

    #[test]
    fn spri_contrail_sampling_honors_keyframe_durations_and_timed_life() {
        let variant = ProjectileSpriVariant {
            img_idx: 0,
            base_size: [0.3, 0.3],
            layer_img_indices: vec![0, 0, 0],
            layer_base_sizes: vec![[0.3, 0.3]; 3],
            layer_anchors: vec![[0.5, 0.5]; 3],
            colors: vec![
                [1.0, 1.0, 1.0, 0.0],
                [1.0, 0.5, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
            ],
            scales: vec![0.0, 1.0, 0.0],
            rotations_rad: vec![0.0; 3],
            durations: vec![4, 6, 10],
            lifetime_ticks: 20,
            loop_count: 8,
            one_shot: false,
            timed_life: true,
        };
        let (kf0, next0, f0) = sample_spri_variant_at_ticks(&variant, 2.0, true).expect("alive");
        assert_eq!((kf0, next0), (0, 1));
        assert!((f0 - 0.5).abs() < 1e-4);

        let (kf1, next1, f1) = sample_spri_variant_at_ticks(&variant, 7.0, true).expect("alive");
        assert_eq!((kf1, next1), (1, 2));
        assert!((f1 - 0.5).abs() < 1e-4);

        assert!(
            sample_spri_variant_at_ticks(&variant, 8.0, true).is_none(),
            "timed_life contrail must expire at loop_count ticks"
        );
    }
}
