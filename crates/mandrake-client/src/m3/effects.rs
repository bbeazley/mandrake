use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_m3_render::{
    LPGR_FLAG_DECREMENT_TARGET_ON_DEATH, LpgrDef, LpgrGroup, LpgrGroupState,
    M3_BILLBOARD_FLAG_PREMULT_ADDITIVE, M3GroundMarkerDraw, PhysDef, SpriDef,
};
#[cfg(test)]
use mandrake_m3_render::{
    LPGR_FLAG_DIES_BELOW_SURFACE, LPGR_FLAG_DIES_WHEN_EMPTY, LPGR_FLAG_USE_OWNER_COLOR,
};
use mandrake_m3_sim::M3SimSnapshot;
use mandrake_render::{BillboardRenderer, TextureAtlas, create_atlas_from_images_with_offsets};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{GrspTag, SpriTag};
use mandrake_view::billboard::BillboardInstance;

use super::map::{M3Map, tag_data};
use super::skmd::{BoneEffectTag, interpolate_fixed_pos, m3_fixed_f32_to_world, m3_fixed_to_world};
use super::textures::{
    decode_txst_m3_spri_rgba_at, decode_txst_sprite_rgba, decode_txst_sprite_rgba_at,
};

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

#[derive(Clone)]
pub(super) struct LpgrChainInfo {
    pub(super) sprites: Vec<LpgrEmitterDesc>,
    pub(super) lights: Vec<(Option<usize>, FourCC)>,
    pub(super) z_offset: f32,
    #[cfg(test)]
    pub(super) dies_below_surface: bool,
    #[cfg(test)]
    pub(super) dies_when_empty: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum DynamicEffectOwner {
    Placed(usize),
    Scenery(usize),
    Monster(i16),
    Projectile(usize),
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

pub(super) fn keyframe_segment(durations: &[u32], len: usize, t: f32) -> (usize, usize, f32) {
    if len <= 1 {
        return (0, 0, 0.0);
    }
    let total: u32 = durations.iter().take(len - 1).copied().sum();
    if total == 0 {
        let scaled = t.clamp(0.0, 1.0) * (len - 1) as f32;
        let i0 = (scaled.floor() as usize).min(len - 1);
        let i1 = (i0 + 1).min(len - 1);
        return (i0, i1, scaled - scaled.floor());
    }
    let target = t.clamp(0.0, 1.0) * total as f32;
    let mut acc = 0.0f32;
    for i in 0..(len - 1) {
        let d = durations.get(i).copied().unwrap_or(0) as f32;
        if d > 0.0 && target <= acc + d {
            return (i, i + 1, ((target - acc) / d).clamp(0.0, 1.0));
        }
        acc += d;
    }
    (len - 1, len - 1, 0.0)
}

pub(super) fn sample_keyframe_color(colors: &[[f32; 4]], durations: &[u32], t: f32) -> [f32; 4] {
    if colors.is_empty() {
        return [0.45, 0.25, 0.0, 0.0];
    }
    let (i0, i1, f) = keyframe_segment(durations, colors.len(), t);
    let a = colors[i0];
    let b = colors[i1];
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
        a[3] + (b[3] - a[3]) * f,
    ]
}

pub(super) fn sample_keyframe_scale(scales: &[f32], durations: &[u32], t: f32) -> f32 {
    if scales.is_empty() {
        return 1.0;
    }
    let (i0, i1, f) = keyframe_segment(durations, scales.len(), t);
    scales[i0] + (scales[i1] - scales[i0]) * f
}

#[derive(Default)]
pub(super) struct DynamicBillboardBuffer {
    pub(super) buffer: Option<wgpu::Buffer>,
    pub(super) capacity: usize,
    pub(super) count: u32,
    pub(super) scratch_bytes: Vec<u8>,
}

impl DynamicBillboardBuffer {
    pub(super) const INSTANCE_BYTES: usize = std::mem::size_of::<BillboardInstance>();

    pub(super) fn encode_instances(&mut self, instances: &[BillboardInstance]) {
        const _: () = assert!(std::mem::size_of::<BillboardInstance>() == 28 * 4);
        self.scratch_bytes.clear();
        self.scratch_bytes
            .reserve(instances.len() * Self::INSTANCE_BYTES);
        for inst in instances {
            for v in inst.position {
                self.scratch_bytes.extend_from_slice(&v.to_ne_bytes());
            }
            self.scratch_bytes
                .extend_from_slice(&inst.flags.to_ne_bytes());
            for v in inst.size {
                self.scratch_bytes.extend_from_slice(&v.to_ne_bytes());
            }
            for v in inst.uv_min {
                self.scratch_bytes.extend_from_slice(&v.to_ne_bytes());
            }
            for v in inst.uv_max {
                self.scratch_bytes.extend_from_slice(&v.to_ne_bytes());
            }
            for v in inst.tint {
                self.scratch_bytes.extend_from_slice(&v.to_ne_bytes());
            }
            for v in inst.anchor {
                self.scratch_bytes.extend_from_slice(&v.to_ne_bytes());
            }
            for v in inst.media {
                self.scratch_bytes.extend_from_slice(&v.to_ne_bytes());
            }
            for v in inst.shade_kpqr {
                self.scratch_bytes.extend_from_slice(&v.to_ne_bytes());
            }
            for v in inst.shade_xyz {
                self.scratch_bytes.extend_from_slice(&v.to_ne_bytes());
            }
        }
    }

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
        self.encode_instances(instances);
        if instances.len() > self.capacity || self.buffer.is_none() {
            let new_cap = instances.len().next_power_of_two().max(64);
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("M3 Dynamic Billboard Instance Buffer"),
                size: (new_cap * Self::INSTANCE_BYTES) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buf, 0, &self.scratch_bytes);
            self.buffer = Some(buf);
            self.capacity = new_cap;
        } else if let Some(buf) = self.buffer.as_ref() {
            queue.write_buffer(buf, 0, &self.scratch_bytes);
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
            lights.push((sprite_idx, FourCC::new(loli_bytes)));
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
    pub(super) density: u16,
    pub(super) mask_w: usize,
    pub(super) mask_h: usize,
    pub(super) mask_pixels: Vec<u8>,
}

pub(super) struct M3GrspSystem {
    pub(super) atlas: TextureAtlas,
    pub(super) slots: Vec<M3GrspSlotData>,
    pub(super) tint: [f32; 4],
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

impl M3GrspSystem {
    pub(super) const CHUNK_RADIUS: i32 = 3;
    pub(super) const MAX_VISIBLE_INSTANCES: usize = 24_000;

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
            let Some((w, h, rgba)) = decode_txst_sprite_rgba(&map.archive, txst_id) else {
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
            let base_w = (max_x - min_x).abs().clamp(0.12, 2.5);
            let base_h = (max_y - min_y).abs().clamp(0.12, 2.5);

            let img_idx = images.len();
            images.push(img);
            offsets.push(((w / 2) as i16, h as i16));
            slots.push(M3GrspSlotData {
                img_idx,
                base_w,
                base_h,
                density: slot.density,
                mask_w: usize::from(mask.width),
                mask_h: usize::from(mask.height),
                mask_pixels: mask.pixels,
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
        let tint = [
            (map.light.shadow_color[0]
                + map.light.ambient_color[0]
                + map.light.sun_color[0] * 0.20)
                .clamp(0.18, 1.0),
            (map.light.shadow_color[1]
                + map.light.ambient_color[1]
                + map.light.sun_color[1] * 0.20)
                .clamp(0.18, 1.0),
            (map.light.shadow_color[2]
                + map.light.ambient_color[2]
                + map.light.sun_color[2] * 0.20)
                .clamp(0.18, 1.0),
            1.0,
        ];

        Some(Self {
            atlas,
            slots,
            tint,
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

        let min_x = ((chunk.0 - Self::CHUNK_RADIUS) * 16).clamp(0, cw);
        let max_x = ((chunk.0 + Self::CHUNK_RADIUS + 1) * 16).clamp(0, cw);
        let min_y = ((chunk.1 - Self::CHUNK_RADIUS) * 16).clamp(0, ch);
        let max_y = ((chunk.1 + Self::CHUNK_RADIUS + 1) * 16).clamp(0, ch);

        self.scratch_instances.clear();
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
                        let scale = 0.85 + (((h2 >> 18) & 0xff) as f32 / 255.0) * 0.35;
                        let col = cx as f32 + jx;
                        let row = cy as f32 + jz;
                        let y = mesh.terrain_height_at(col, row);
                        self.scratch_instances.push(BillboardInstance {
                            position: [half_w - col, y, row - half_d],
                            flags: M3_BILLBOARD_FLAG_CYLINDRICAL,
                            size: [slot.base_w * scale, slot.base_h * scale],
                            uv_min: frame.uv_min,
                            uv_max: frame.uv_max,
                            tint: self.tint,
                            anchor: [0.5, 1.0],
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

        let _ = billboard_renderer;
        self.instances_buf
            .upload(device, queue, &self.scratch_instances);
    }
}

pub(super) struct M3WeatherRain {
    pub(super) atlas: TextureAtlas,
    pub(super) def: crate::particles::ParticleDefinition,
    pub(super) base_size: [f32; 2],
    pub(super) last_key: Option<(u32, [u32; 3])>,
    pub(super) instances_buf: DynamicBillboardBuffer,
    pub(super) scratch_instances: Vec<BillboardInstance>,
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
        let def = crate::particles::ParticleDefinition::parse(&part_raw)?;
        let spri_raw = tag_data(&map.archive, b"spri", def.collection_reference)?;
        let spri = SpriTag::from_bytes(&spri_raw).ok()?;
        let layer = spri.layers.first()?;
        let txst_id = layer.texture_stack?;
        let (w, h, rgba) = decode_txst_sprite_rgba_at(
            &map.archive,
            txst_id,
            layer.stack_index as usize,
            layer.texture_index as usize,
        )?;
        let img = image::RgbaImage::from_raw(w, h, rgba)?;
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
        let scale = if def.scale > 0 {
            f32::from(def.scale) / 256.0
        } else {
            1.0
        };
        let base_w = ((max_x - min_x).abs().clamp(0.04, 1.5)) * scale * 0.45;
        let base_h = ((max_y - min_y).abs().clamp(0.15, 2.5)) * scale * 1.15;
        let atlas = create_atlas_from_images_with_offsets(
            device,
            queue,
            &billboard_renderer.texture_bind_group_layout,
            &[img],
            &[((w / 2) as i16, (h / 2) as i16)],
        );
        Some(Self {
            atlas,
            def,
            base_size: [base_w, base_h],
            last_key: None,
            instances_buf: DynamicBillboardBuffer::default(),
            scratch_instances: Vec::new(),
        })
    }

    pub(super) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &mut BillboardRenderer,
        camera_target: [f32; 3],
        sim_tick: u32,
    ) {
        let key = (
            sim_tick,
            [
                camera_target[0].to_bits(),
                camera_target[1].to_bits(),
                camera_target[2].to_bits(),
            ],
        );
        if self.last_key == Some(key) {
            return;
        }
        let Some(frame) = self.atlas.frames.first() else {
            return;
        };
        self.last_key = Some(key);
        let grid = f32::from(self.def.grid.max(4));
        let top = f32::from(self.def.top) / 512.0;
        let floor = f32::from(self.def.floor) / 512.0;
        let height_span = (top - floor).max(2.0);
        let count = ((self.def.count.max(1) as usize) / 24).clamp(8, 32);
        let t = sim_tick as f32;
        let vx_base = self.def.velocity[0] as f32 / (65536.0 * 512.0);
        let vz_base = self.def.velocity[1] as f32 / (65536.0 * 512.0);
        let vy_base = self.def.velocity[2] as f32 / (65536.0 * 512.0);
        let vx_range = self.def.velocity_range[0] as f32 / (65536.0 * 512.0);
        let vz_range = self.def.velocity_range[1] as f32 / (65536.0 * 512.0);

        let tile_x0 = (camera_target[0] / grid).floor() as i32 - 2;
        let tile_z0 = (camera_target[2] / grid).floor() as i32 - 2;
        self.scratch_instances.clear();
        let tint = [0.65, 0.72, 0.68, 0.20];

        for i in 0..count {
            let h1 = grsp_hash((i as u32).wrapping_mul(2_654_435_761) ^ 0x517c_c1b7);
            let h2 = grsp_hash(h1 ^ 0x9e37_79b9);
            let rx = ((h1 & 0xffff) as f32) / 65536.0;
            let rz = (((h1 >> 16) & 0xffff) as f32) / 65536.0;
            let ry = ((h2 & 0xffff) as f32) / 65536.0;
            let rvx = (((h2 >> 16) & 0xff) as f32) / 255.0;
            let rvz = (((h2 >> 24) & 0xff) as f32) / 255.0;

            let vx = vx_base + rvx * vx_range;
            let vz = vz_base + rvz * vz_range;
            let vy = if vy_base.abs() > 1e-4 { vy_base } else { -0.25 };

            let lx = (rx * grid - vx * t).rem_euclid(grid);
            let lz = (rz * grid + vz * t).rem_euclid(grid);
            let ly = floor + (ry * height_span + vy * t).rem_euclid(height_span);

            for tz in tile_z0..=(tile_z0 + 4) {
                for tx in tile_x0..=(tile_x0 + 4) {
                    let wx = tx as f32 * grid + lx;
                    let wz = tz as f32 * grid + lz;
                    let dx = wx - camera_target[0];
                    let dz = wz - camera_target[2];
                    if dx * dx + dz * dz > 22.0 * 22.0 {
                        continue;
                    }
                    self.scratch_instances.push(BillboardInstance {
                        position: [wx, camera_target[1] + ly, wz],
                        flags: M3_BILLBOARD_FLAG_CYLINDRICAL,
                        size: self.base_size,
                        uv_min: frame.uv_min,
                        uv_max: frame.uv_max,
                        tint,
                        anchor: [0.5, 0.5],
                        media: [0.0; 4],
                        shade_kpqr: [1.0, 0.0, 0.0, 0.0],
                        shade_xyz: [0.0; 4],
                    });
                }
            }
        }

        let _ = billboard_renderer;
        self.instances_buf
            .upload(device, queue, &self.scratch_instances);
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
    pub(super) world_pos: [f32; 3],
    pub(super) z_offset: f32,
    pub(super) phase: f32,
    pub(super) sprite_tag: FourCC,
    pub(super) group: LpgrGroup,
    pub(super) loli_tag: Option<FourCC>,
}

pub(super) struct M3DynamicEffects {
    pub(super) images: Vec<image::RgbaImage>,
    pub(super) offsets: Vec<(i16, i16)>,
    pub(super) spri_cache: HashMap<FourCC, Option<CachedSpri>>,
    pub(super) groups: HashMap<DynamicLpgrKey, (FourCC, LpgrGroup)>,
    pub(super) detached_groups: Vec<DetachedLpgr>,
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

    pub(super) fn spawn_detached(
        &mut self,
        archive: &TagArchive,
        mesh: &mandrake_tag::mesh::MeshTag,
        world_pos: [f32; 3],
        chain: &LpgrChainInfo,
        owner_color: Option<[u8; 3]>,
        seed_base: u32,
    ) {
        let origin_fixed = lpgr_world_to_fixed(mesh, world_pos);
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
            let group = LpgrGroup::new(
                desc.def,
                desc.phys,
                spri_def,
                origin_fixed,
                0,
                owner_color,
                seed,
            );
            let loli_tag = chain
                .lights
                .iter()
                .find_map(|&(sidx, loli)| (sidx == Some(chain_idx)).then_some(loli));
            self.detached_groups.push(DetachedLpgr {
                world_pos,
                z_offset: chain.z_offset,
                phase: (seed_base as f32) * 0.73 + (chain_idx as f32) * 0.41,
                sprite_tag: desc.sprite_tag,
                group,
                loli_tag,
            });
        }
    }

    pub(super) fn detached_lights(
        &self,
    ) -> impl Iterator<Item = ([f32; 3], f32, f32, FourCC)> + '_ {
        self.detached_groups.iter().filter_map(|d| {
            if d.group.state == LpgrGroupState::Dead {
                return None;
            }
            let loli = d.loli_tag?;
            Some((d.world_pos, d.z_offset, d.phase, loli))
        })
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
        sim_tick: u32,
        render_alpha: f32,
    ) {
        if emitters.is_empty() && self.detached_groups.is_empty() {
            self.groups.clear();
            self.last_tick = Some(sim_tick);
            self.instances_buf.clear();
            return;
        }
        for inp in emitters {
            self.ensure_spri(archive, inp.desc.sprite_tag);
        }
        if self.dirty && !self.images.is_empty() {
            self.atlas = Some(create_atlas_from_images_with_offsets(
                device,
                queue,
                &billboard_renderer.texture_bind_group_layout,
                &self.images,
                &self.offsets,
            ));
            self.dirty = false;
        }
        let Some(atlas) = self.atlas.as_ref() else {
            self.instances_buf.clear();
            return;
        };

        let dt = match self.last_tick {
            None => 0,
            Some(prev) if sim_tick < prev => {
                self.groups.clear();
                self.detached_groups.clear();
                0
            }
            Some(prev) => (sim_tick - prev).min(15),
        };
        self.last_tick = Some(sim_tick);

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
            for detached in &mut self.detached_groups {
                let spri_def = self
                    .spri_cache
                    .get(&detached.sprite_tag)
                    .and_then(Option::as_ref)
                    .map(|s| &s.def);
                for _ in 0..dt {
                    detached
                        .group
                        .step_tick(spri_def, |fx, fy| surface_z_fixed(mesh, fx, fy));
                }
            }
            self.detached_groups
                .retain(|d| d.group.state != LpgrGroupState::Dead);
        }

        self.scratch_instances.clear();
        for (spri_tag, group) in self.groups.values() {
            let Some(Some(spri)) = self.spri_cache.get(spri_tag) else {
                continue;
            };
            group.emit_billboards(
                &spri.def,
                |layer_idx| {
                    let frame_idx = spri.layer_frames.get(layer_idx).copied().flatten()?;
                    atlas.frames.get(frame_idx)
                },
                |fx, fy, fz| m3_fixed_f32_to_world(mesh, fx, fy, fz),
                render_alpha,
                &mut self.scratch_instances,
            );
        }
        for detached in &self.detached_groups {
            let Some(Some(spri)) = self.spri_cache.get(&detached.sprite_tag) else {
                continue;
            };
            detached.group.emit_billboards(
                &spri.def,
                |layer_idx| {
                    let frame_idx = spri.layer_frames.get(layer_idx).copied().flatten()?;
                    atlas.frames.get(frame_idx)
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

#[derive(Clone)]
pub(super) struct ProjectileSpriVariant {
    pub(super) img_idx: usize,
    pub(super) base_size: [f32; 2],
    pub(super) colors: Vec<[f32; 4]>,
    pub(super) scales: Vec<f32>,
    pub(super) durations: Vec<u32>,
    pub(super) lifetime_ticks: u32,
}

#[derive(Clone)]
pub(super) struct ProjectileSpriEntry {
    pub(super) variants: Vec<ProjectileSpriVariant>,
}

pub(super) struct ProjectilePendingSpri {
    pub(super) pos: [f32; 3],
    pub(super) img_idx: usize,
    pub(super) size: [f32; 2],
    pub(super) tint: [f32; 4],
}

pub(super) struct M3ProjectileSprites {
    pub(super) images: Vec<image::RgbaImage>,
    pub(super) offsets: Vec<(i16, i16)>,
    pub(super) spri_entries: HashMap<FourCC, Option<ProjectileSpriEntry>>,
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
            atlas: None,
            dirty: false,
            instances_buf: DynamicBillboardBuffer::default(),
            scratch_pending: Vec::new(),
            scratch_instances: Vec::new(),
        }
    }

    pub(super) fn ensure_spri(
        &mut self,
        archive: &TagArchive,
        spri_id: FourCC,
    ) -> Option<&ProjectileSpriEntry> {
        if !self.spri_entries.contains_key(&spri_id) {
            let loaded = tag_data(archive, b"spri", spri_id)
                .and_then(|raw| SpriTag::from_bytes(&raw).ok())
                .and_then(|spri| {
                    let mut layer_entries: Vec<Option<(usize, [f32; 2])>> =
                        Vec::with_capacity(spri.layers.len());
                    for layer in &spri.layers {
                        let loaded_layer = layer.texture_stack.and_then(|txst_id| {
                            let (w, h, rgba) = decode_txst_m3_spri_rgba_at(
                                archive,
                                txst_id,
                                layer.stack_index as usize,
                                layer.texture_index as usize,
                            )?;
                            let img = image::RgbaImage::from_raw(w, h, rgba)?;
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
                            let bw = (max_x - min_x).abs().clamp(0.08, 4.0);
                            let bh = (max_y - min_y).abs().clamp(0.08, 4.0);
                            let idx = self.images.len();
                            self.images.push(img);
                            self.offsets.push(((w / 2) as i16, (h / 2) as i16));
                            self.dirty = true;
                            Some((idx, [bw, bh]))
                        });
                        layer_entries.push(loaded_layer);
                    }

                    let mut variants = Vec::new();
                    for anim in &spri.animations {
                        let layer_idx = anim.layer_indices.first().copied().unwrap_or(0) as usize;
                        let Some(&(img_idx, base_size)) = layer_entries
                            .get(layer_idx)
                            .and_then(Option::as_ref)
                            .or_else(|| layer_entries.iter().flatten().next())
                        else {
                            continue;
                        };
                        let dur_sum: u32 = anim
                            .durations
                            .iter()
                            .copied()
                            .fold(0u32, u32::saturating_add);
                        let lifetime_ticks = if dur_sum > 0 {
                            dur_sum
                        } else if anim.duration > 0 {
                            anim.duration
                        } else {
                            12
                        };
                        variants.push(ProjectileSpriVariant {
                            img_idx,
                            base_size,
                            colors: anim.colors.clone(),
                            scales: anim.scales.clone(),
                            durations: anim.durations.clone(),
                            lifetime_ticks,
                        });
                    }
                    if variants.is_empty()
                        && let Some(&(img_idx, base_size)) = layer_entries.iter().flatten().next()
                    {
                        variants.push(ProjectileSpriVariant {
                            img_idx,
                            base_size,
                            colors: vec![[1.0, 1.0, 1.0, 1.0]],
                            scales: vec![1.0],
                            durations: vec![12],
                            lifetime_ticks: 12,
                        });
                    }
                    if variants.is_empty() {
                        None
                    } else {
                        Some(ProjectileSpriEntry { variants })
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
        camera_target: [f32; 3],
        cull_radius_sq: f32,
    ) {
        let mut pending = std::mem::take(&mut self.scratch_pending);
        pending.clear();
        let sim_tick = snapshot.tick;

        for ev in &snapshot.sprite_contrails {
            let age = sim_tick.saturating_sub(ev.tick);
            let world_pos = m3_fixed_to_world(&map.mesh.mesh, ev.x, ev.y, ev.z);
            let dx = world_pos[0] - camera_target[0];
            let dz = world_pos[2] - camera_target[2];
            if dx * dx + dz * dz > cull_radius_sq {
                continue;
            }
            let Some(entry) = self.ensure_spri(&map.archive, ev.spri_tag) else {
                continue;
            };
            let hash = (ev.tick as usize).wrapping_mul(2_654_435_761)
                ^ (ev.x as usize).wrapping_mul(224_682_251)
                ^ (ev.y as usize).wrapping_mul(3_266_489_917);
            let variant = &entry.variants[hash % entry.variants.len()];
            if age > variant.lifetime_ticks {
                continue;
            }
            let t = (age as f32 + 0.5) / (variant.lifetime_ticks as f32 + 1.0);
            let kf_scale = sample_keyframe_scale(&variant.scales, &variant.durations, t).max(0.15);
            let tint = sample_keyframe_color(&variant.colors, &variant.durations, t);
            if tint[3] <= 0.01 && tint[0] <= 0.01 && tint[1] <= 0.01 && tint[2] <= 0.01 {
                continue;
            }
            pending.push(ProjectilePendingSpri {
                pos: world_pos,
                img_idx: variant.img_idx,
                size: [
                    variant.base_size[0] * kf_scale,
                    variant.base_size[1] * kf_scale,
                ],
                tint,
            });
        }

        for (proj_idx, p) in snapshot.projectiles.iter().enumerate() {
            let Some(spri_id) = p.spri_tag else {
                continue;
            };
            let prev_p = prev_snapshot.and_then(|ps| {
                let &pi = prev_proj_lookup.get(&p.object_index)?;
                ps.projectiles
                    .get(pi)
                    .filter(|pp| pp.proj_tag == p.proj_tag)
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
            let Some(entry) = self.ensure_spri(&map.archive, spri_id) else {
                continue;
            };
            let variant = &entry.variants[proj_idx % entry.variants.len()];
            let t = 0.35f32;
            let kf_scale = sample_keyframe_scale(&variant.scales, &variant.durations, t).max(0.25);
            let tint = sample_keyframe_color(&variant.colors, &variant.durations, t);
            let scale = if p.scale > 0 {
                f32::from(p.scale) / 256.0
            } else {
                1.0
            };
            pending.push(ProjectilePendingSpri {
                pos: world_pos,
                img_idx: variant.img_idx,
                size: [
                    variant.base_size[0] * kf_scale * scale,
                    variant.base_size[1] * kf_scale * scale,
                ],
                tint,
            });
        }

        if self.dirty && !self.images.is_empty() {
            self.atlas = Some(create_atlas_from_images_with_offsets(
                device,
                queue,
                &billboard_renderer.texture_bind_group_layout,
                &self.images,
                &self.offsets,
            ));
            self.dirty = false;
        }
        let Some(atlas) = self.atlas.as_ref() else {
            self.scratch_pending = pending;
            self.instances_buf.clear();
            return;
        };
        self.scratch_instances.clear();
        for item in pending.drain(..) {
            if let Some(frame) = atlas.frames.get(item.img_idx) {
                self.scratch_instances.push(BillboardInstance {
                    position: item.pos,
                    flags: M3_BILLBOARD_FLAG_PREMULT_ADDITIVE,
                    size: item.size,
                    uv_min: frame.uv_min,
                    uv_max: frame.uv_max,
                    tint: item.tint,
                    anchor: [0.5, 0.5],
                    media: [0.0; 4],
                    shade_kpqr: [1.0, 0.0, 0.0, 0.0],
                    shade_xyz: [0.0; 4],
                });
            }
        }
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
    let cell = mesh.cells.get(idx)?;
    let (hi, lo) = cell.terrain_types();
    let sx = x & 0x1ff;
    let sy = y & 0x1ff;
    let low_tri = if ((col ^ row) & 1) != 0 {
        sy >= 0x200 - sx
    } else {
        sy <= sx
    };
    Some(usize::from(if low_tri { lo } else { hi }))
}

pub(super) fn m3_marker_kind_for_slot(
    mesh: &mandrake_tag::mesh::MeshTag,
    x: i32,
    y: i32,
    default_kind: M3GroundMarkerKind,
) -> M3GroundMarkerKind {
    match m3_terrain_type_at(mesh, x, y) {
        None | Some(1 | 7) => M3GroundMarkerKind::Impassable,
        Some(_) => default_kind,
    }
}

#[cfg(test)]
mod tests {
    use mandrake_tag::m3::open_m3_tags;

    use super::super::effects::*;

    #[test]
    fn blood_spri_loads_all_variants_and_clamped_pose_stops_at_final_frame() {
        let game_dir = mandrake_m3_sim::m3_dir();
        if !game_dir.join("tags/small.tag").is_file() {
            return;
        }
        let archive = open_m3_tags(&game_dir).expect("open Myth III tags");
        let mut proj_sprites = M3ProjectileSprites::new();
        let entry = proj_sprites
            .ensure_spri(&archive, FourCC(*b"bloo"))
            .expect("bloo spri loads");
        assert_eq!(
            entry.variants.len(),
            3,
            "expected 3 blood sprite variants, got {}",
            entry.variants.len()
        );
        assert!(
            entry.variants.iter().all(|v| v.lifetime_ticks > 0),
            "expected positive keyframe lifetime on blood variants"
        );
        // Layer 2 (fi1l) is RGB-only JPEG and must decode with alpha = 0 for additive blending.
        let fi1l_idx = entry.variants[2].img_idx;
        let fi1l_img = &proj_sprites.images[fi1l_idx];
        assert!(
            fi1l_img.pixels().all(|p| p[3] == 0),
            "RGB-only spri layer must have alpha = 0"
        );
    }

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
            lights: vec![(Some(0), FourCC(*b"02tl"))],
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
}
