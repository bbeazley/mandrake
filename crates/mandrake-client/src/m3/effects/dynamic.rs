use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_m3_render::lpgr::LPGR_FLAG_HAS_FADE_OUT;
use mandrake_m3_render::{
    FireSparkInstance, FireVolumeInstance, GroundFireCardInstance, LPGR_FLAG_DIES_WHEN_EMPTY,
    LpgrGroup, LpgrGroupState, LpgrTargetBounds,
};
use mandrake_render::billboard::grow_atlas_append;
use mandrake_render::{BillboardRenderer, TextureAtlas};
use mandrake_tag::TagArchive;
use mandrake_view::billboard::BillboardInstance;

use super::super::enhanced_fire::{
    AirborneFireBrand, EnhancedFireSink, FireballMotion, GroundFireMotionState,
    collect_lpgr_enhanced_fire,
};
use super::super::map::tag_data;
use super::super::skmd::m3_fixed_to_world;
use super::*;

pub(in crate::m3) struct DynamicLpgrInput {
    pub(in crate::m3) key: DynamicLpgrKey,
    pub(in crate::m3) render_world_pos: [f32; 3],
    pub(in crate::m3) sim_world_pos: [f32; 3],
    pub(in crate::m3) spawn_prev_world_pos: Option<[f32; 3]>,
    pub(in crate::m3) world_vel: Option<[f32; 3]>,
    pub(in crate::m3) desc: LpgrEmitterDesc,
    pub(in crate::m3) phase: f32,
    pub(in crate::m3) owner_color: Option<[u8; 3]>,
}

const AIRBORNE_HEIGHT_THRESHOLD: f32 = 0.14;
const AIRBORNE_SPEED_THRESHOLD: f32 = 1.2;
const AIRBORNE_SAFETY_CAP_TICKS: u32 = 40;

#[derive(Clone, Copy, Debug)]
pub(in crate::m3) struct DynamicLpgrMotionState {
    pub(in crate::m3) cur_world_pos: [f32; 3],
    pub(in crate::m3) render_world_pos: [f32; 3],
    pub(in crate::m3) velocity_world: [f32; 3],
    pub(in crate::m3) speed_world: f32,
    pub(in crate::m3) last_travel_dir: Option<[f32; 3]>,
    pub(in crate::m3) total_live_ticks: u32,
    pub(in crate::m3) landed: bool,
    pub(in crate::m3) had_airborne_flight: bool,
    pub(in crate::m3) landed_live_ticks: u32,
    pub(in crate::m3) stationary_ticks: u32,
    pub(in crate::m3) fully_grown: bool,
}

pub(super) fn terrain_height_for_world(
    mesh: &mandrake_tag::mesh::MeshTag,
    world_pos: [f32; 3],
    origin_fixed: [i32; 3],
) -> f32 {
    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;
    let col = half_w - world_pos[0];
    let row = world_pos[2] + half_d;
    let terrain_y = mesh.terrain_height_at(col, row);
    let surface_y = surface_z_fixed(mesh, origin_fixed[0], origin_fixed[1]) as f32 / 512.0;
    terrain_y.max(surface_y)
}

pub(super) fn vec3_len(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn is_ground_fire_or_smoke_sprite(spri_tag: FourCC) -> bool {
    matches!(&spri_tag.0, b"grfi" | b"grfj" | b"grfs")
}

fn dynamic_lpgr_fire_seed(key: &DynamicLpgrKey) -> u32 {
    (key.2 as u32).wrapping_mul(374_761_393)
        ^ (key.3 as u32).wrapping_mul(668_265_263)
        ^ u32::from_be_bytes(key.1.0)
}

pub(in crate::m3) struct DetachedLpgr {
    pub(in crate::m3) chain_id: u64,
    pub(in crate::m3) chain_idx: usize,
    pub(in crate::m3) world_pos: [f32; 3],
    pub(in crate::m3) z_offset: f32,
    pub(in crate::m3) phase: f32,
    pub(in crate::m3) fire_seed: u32,
    pub(in crate::m3) fireball_motion: Option<FireballMotion>,
    pub(in crate::m3) live_ticks: Option<u32>,
    pub(in crate::m3) fully_grown: bool,
    pub(in crate::m3) sprite_tag: FourCC,
    pub(in crate::m3) group: LpgrGroup,
    pub(in crate::m3) loli_tag: Option<FourCC>,
}

pub(in crate::m3) struct DetachedLight {
    pub(in crate::m3) world_pos: [f32; 3],
    pub(in crate::m3) z_offset: f32,
    pub(in crate::m3) phase: f32,
    pub(in crate::m3) loli_tag: FourCC,
    pub(in crate::m3) age_ticks: u32,
    pub(in crate::m3) fade_in_ticks: u32,
    pub(in crate::m3) hold_ticks: u32,
    pub(in crate::m3) fade_out_ticks: u32,
}

impl DetachedLight {
    pub(in crate::m3) fn intensity_scale(&self) -> f32 {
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

    pub(in crate::m3) fn is_alive(&self) -> bool {
        self.age_ticks < self.fade_in_ticks + self.hold_ticks + self.fade_out_ticks
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DynamicEffectsRenderKey {
    sim_tick: u32,
    alpha_bits: u32,
    eye_bits: [u32; 3],
    target_bits: [u32; 3],
    state_revision: u64,
    fire_t_sec_bits: Option<u32>,
}

pub(in crate::m3) struct M3DynamicEffects {
    pub(in crate::m3) pending_images: Vec<image::RgbaImage>,
    pub(in crate::m3) pending_offsets: Vec<(i16, i16)>,
    pub(in crate::m3) spri_cache: HashMap<FourCC, Option<CachedSpri>>,
    pub(in crate::m3) groups: HashMap<DynamicLpgrKey, (FourCC, LpgrGroup)>,
    pub(in crate::m3) group_motion: HashMap<DynamicLpgrKey, DynamicLpgrMotionState>,
    pub(in crate::m3) detached_groups: Vec<DetachedLpgr>,
    pub(in crate::m3) next_chain_id: u64,
    pub(in crate::m3) detached_standalone_lights: Vec<DetachedLight>,
    pub(in crate::m3) last_tick: Option<u32>,
    pub(in crate::m3) atlas: Option<TextureAtlas>,
    pub(in crate::m3) instances_buf: DynamicBillboardBuffer,
    pub(in crate::m3) scratch_instances: Vec<BillboardInstance>,
    pub(in crate::m3) scratch_active_keys: std::collections::HashSet<DynamicLpgrKey>,
    cached_fire_ground_cards: Vec<GroundFireCardInstance>,
    cached_fire_volumes: Vec<FireVolumeInstance>,
    cached_fire_sparks: Vec<FireSparkInstance>,
    state_revision: u64,
    last_render_key: Option<DynamicEffectsRenderKey>,
    #[cfg(test)]
    pub(super) upload_count: u64,
}

impl M3DynamicEffects {
    pub(in crate::m3) fn new() -> Self {
        Self {
            pending_images: Vec::new(),
            pending_offsets: Vec::new(),
            spri_cache: HashMap::new(),
            groups: HashMap::new(),
            group_motion: HashMap::new(),
            detached_groups: Vec::new(),
            next_chain_id: 0,
            detached_standalone_lights: Vec::new(),
            last_tick: None,
            atlas: None,
            instances_buf: DynamicBillboardBuffer::default(),
            scratch_instances: Vec::new(),
            scratch_active_keys: std::collections::HashSet::new(),
            cached_fire_ground_cards: Vec::new(),
            cached_fire_volumes: Vec::new(),
            cached_fire_sparks: Vec::new(),
            state_revision: 0,
            last_render_key: None,
            #[cfg(test)]
            upload_count: 0,
        }
    }

    pub(in crate::m3) fn reset(&mut self) {
        self.groups.clear();
        self.group_motion.clear();
        self.detached_groups.clear();
        self.detached_standalone_lights.clear();
        self.cached_fire_ground_cards.clear();
        self.cached_fire_volumes.clear();
        self.cached_fire_sparks.clear();
        self.last_tick = None;
        self.state_revision = self.state_revision.wrapping_add(1);
        self.last_render_key = None;
    }

    pub(in crate::m3) fn ensure_spri(&mut self, archive: &TagArchive, spri_id: FourCC) {
        if !self.spri_cache.contains_key(&spri_id) {
            let base_index = self.atlas.as_ref().map_or(0, TextureAtlas::frame_count);
            let loaded = load_spri_into_atlas_at(
                archive,
                spri_id,
                base_index,
                &mut self.pending_images,
                &mut self.pending_offsets,
            );
            self.spri_cache.insert(spri_id, loaded);
        }
    }

    pub(in crate::m3) fn flush_atlas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &BillboardRenderer,
    ) {
        if self.pending_images.is_empty() {
            return;
        }
        let next_atlas = grow_atlas_append(
            device,
            queue,
            &billboard_renderer.texture_bind_group_layout,
            self.atlas.as_ref(),
            &self.pending_images,
            &self.pending_offsets,
        );
        self.atlas = Some(next_atlas);
        self.pending_images.clear();
        self.pending_images.shrink_to_fit();
        self.pending_offsets.clear();
        self.pending_offsets.shrink_to_fit();
        self.state_revision = self.state_revision.wrapping_add(1);
        self.last_render_key = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::m3) fn spawn_detached(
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
        self.state_revision = self.state_revision.wrapping_add(1);
        self.last_render_key = None;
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
            let phase = (seed_base as f32) * 0.73 + (chain_idx as f32) * 0.41;
            self.detached_groups.push(DetachedLpgr {
                chain_id,
                chain_idx,
                world_pos,
                z_offset: light_match.map_or(chain.z_offset, |l| l.z_offset),
                phase,
                fire_seed: phase.to_bits(),
                fireball_motion: None,
                live_ticks: None,
                fully_grown: false,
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

    pub(in crate::m3) fn detached_lights(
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

    #[cfg(all(test, feature = "slow-tests"))]
    #[allow(clippy::too_many_arguments)]
    pub(in crate::m3) fn update(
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
        self.update_with_fire(
            device,
            queue,
            billboard_renderer,
            archive,
            mesh,
            emitters,
            extinguished,
            camera_eye,
            camera_target,
            sim_tick,
            render_alpha,
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::m3) fn update_with_fire(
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
        mut enhanced_fire: Option<EnhancedFireSink<'_>>,
    ) {
        if emitters.is_empty()
            && self.groups.is_empty()
            && self.detached_groups.is_empty()
            && self.detached_standalone_lights.is_empty()
        {
            self.group_motion.clear();
            self.cached_fire_ground_cards.clear();
            self.cached_fire_volumes.clear();
            self.cached_fire_sparks.clear();
            self.last_tick = Some(sim_tick);
            self.last_render_key = None;
            self.instances_buf.clear();
            return;
        }
        let render_key = DynamicEffectsRenderKey {
            sim_tick,
            alpha_bits: render_alpha.to_bits(),
            eye_bits: [
                camera_eye[0].to_bits(),
                camera_eye[1].to_bits(),
                camera_eye[2].to_bits(),
            ],
            target_bits: [
                camera_target[0].to_bits(),
                camera_target[1].to_bits(),
                camera_target[2].to_bits(),
            ],
            state_revision: self.state_revision,
            fire_t_sec_bits: enhanced_fire.as_ref().map(|s| s.t_sec.to_bits()),
        };
        if self.last_tick == Some(sim_tick)
            && self.pending_images.is_empty()
            && self.last_render_key == Some(render_key)
        {
            self.scratch_active_keys.clear();
            let mut all_present = true;
            for inp in emitters {
                if extinguished.contains(&inp.key) {
                    continue;
                }
                if !self.groups.contains_key(&inp.key)
                    || !self.group_motion.get(&inp.key).is_some_and(|m| {
                        m.render_world_pos[0].to_bits() == inp.render_world_pos[0].to_bits()
                            && m.render_world_pos[1].to_bits() == inp.render_world_pos[1].to_bits()
                            && m.render_world_pos[2].to_bits() == inp.render_world_pos[2].to_bits()
                    })
                {
                    all_present = false;
                    break;
                }
                self.scratch_active_keys.insert(inp.key);
            }
            if all_present && self.scratch_active_keys.len() == self.groups.len() {
                if let Some(sink) = enhanced_fire.as_mut() {
                    sink.ground_cards
                        .extend_from_slice(&self.cached_fire_ground_cards);
                    sink.volumes.extend_from_slice(&self.cached_fire_volumes);
                    sink.sparks.extend_from_slice(&self.cached_fire_sparks);
                }
                return;
            }
        }
        for inp in emitters {
            self.ensure_spri(archive, inp.desc.sprite_tag);
        }
        self.flush_atlas(device, queue, billboard_renderer);

        let is_initial_frame = self.last_tick.is_none() || sim_tick == 0;
        let dt = match self.last_tick {
            None => 0,
            Some(prev) if sim_tick < prev => {
                self.groups.clear();
                self.group_motion.clear();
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
            self.cached_fire_ground_cards.clear();
            self.cached_fire_volumes.clear();
            self.cached_fire_sparks.clear();
            self.last_render_key = None;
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
            let origin_fixed = lpgr_world_to_fixed(mesh, inp.sim_world_pos);
            let is_proj_owner = matches!(
                inp.key.0,
                DynamicEffectOwner::Projectile(_) | DynamicEffectOwner::SkelModel(_)
            );
            let height_above_terrain = inp.sim_world_pos[1]
                - terrain_height_for_world(mesh, inp.sim_world_pos, origin_fixed);

            if let Some((_, group)) = self.groups.get_mut(&inp.key) {
                if let Some(motion) = self.group_motion.get_mut(&inp.key) {
                    motion.render_world_pos = inp.render_world_pos;
                }
                if dt == 1 {
                    group.advance_tick_with_origin(origin_fixed, 0, spri_def, |fx, fy| {
                        surface_z_fixed(mesh, fx, fy)
                    });
                } else if dt > 1 {
                    let prev_base = [
                        group.origin_fixed[0],
                        group.origin_fixed[1],
                        group.origin_fixed[2].wrapping_sub(group.z_offset_accum),
                    ];
                    let total_dx = i64::from(origin_fixed[0]) - i64::from(prev_base[0]);
                    let total_dy = i64::from(origin_fixed[1]) - i64::from(prev_base[1]);
                    let total_dz = i64::from(origin_fixed[2]) - i64::from(prev_base[2]);
                    let teleported = total_dx.abs() > 4 * 512
                        || total_dy.abs() > 4 * 512
                        || total_dz.abs() > 4 * 512;
                    if teleported {
                        group.advance_tick_with_origin(origin_fixed, 0, spri_def, |fx, fy| {
                            surface_z_fixed(mesh, fx, fy)
                        });
                        for _ in 1..dt {
                            group.step_tick(spri_def, |fx, fy| surface_z_fixed(mesh, fx, fy));
                        }
                    } else {
                        for step in 1..=dt {
                            let step_origin = if step == dt {
                                origin_fixed
                            } else {
                                [
                                    prev_base[0].wrapping_add(
                                        ((total_dx * i64::from(step)) / i64::from(dt)) as i32,
                                    ),
                                    prev_base[1].wrapping_add(
                                        ((total_dy * i64::from(step)) / i64::from(dt)) as i32,
                                    ),
                                    prev_base[2].wrapping_add(
                                        ((total_dz * i64::from(step)) / i64::from(dt)) as i32,
                                    ),
                                ]
                            };
                            group.advance_tick_with_origin(step_origin, 0, spri_def, |fx, fy| {
                                surface_z_fixed(mesh, fx, fy)
                            });
                        }
                    }
                }
                if dt > 0 {
                    if let Some(motion) = self.group_motion.get_mut(&inp.key) {
                        let inv_dt_sec = 30.0 / (dt as f32);
                        let disp_vel = [
                            (inp.sim_world_pos[0] - motion.cur_world_pos[0]) * inv_dt_sec,
                            (inp.sim_world_pos[1] - motion.cur_world_pos[1]) * inv_dt_sec,
                            (inp.sim_world_pos[2] - motion.cur_world_pos[2]) * inv_dt_sec,
                        ];
                        let disp_speed = vec3_len(disp_vel);
                        let (vel, speed) = match inp.world_vel {
                            Some(sv) => {
                                let sv_speed = vec3_len(sv);
                                if sv_speed < 1e-3 && disp_speed > 0.5 {
                                    (disp_vel, disp_speed)
                                } else {
                                    (sv, sv_speed)
                                }
                            }
                            None => (disp_vel, disp_speed),
                        };
                        motion.cur_world_pos = inp.sim_world_pos;
                        motion.velocity_world = vel;
                        motion.speed_world = speed;
                        if speed > 0.25 {
                            motion.last_travel_dir =
                                Some([vel[0] / speed, vel[1] / speed, vel[2] / speed]);
                        }
                        motion.total_live_ticks = motion.total_live_ticks.saturating_add(dt);
                        if speed <= 0.15 {
                            motion.stationary_ticks = motion.stationary_ticks.saturating_add(dt);
                        } else {
                            motion.stationary_ticks = 0;
                        }
                        if !motion.fully_grown {
                            if is_proj_owner {
                                if !motion.landed {
                                    let on_terrain = height_above_terrain
                                        <= AIRBORNE_HEIGHT_THRESHOLD
                                        && speed <= AIRBORNE_SPEED_THRESHOLD;
                                    let rested_on_surface = motion.stationary_ticks >= 3;
                                    let safety_capped =
                                        motion.total_live_ticks >= AIRBORNE_SAFETY_CAP_TICKS;
                                    if on_terrain || rested_on_surface || safety_capped {
                                        motion.landed = true;
                                        motion.landed_live_ticks = 0;
                                    }
                                } else if motion.total_live_ticks <= 1
                                    && (height_above_terrain > AIRBORNE_HEIGHT_THRESHOLD
                                        || speed > AIRBORNE_SPEED_THRESHOLD)
                                {
                                    motion.landed = false;
                                    motion.had_airborne_flight = true;
                                    motion.landed_live_ticks = 0;
                                } else {
                                    motion.landed_live_ticks =
                                        motion.landed_live_ticks.saturating_add(dt);
                                }
                            } else {
                                motion.landed_live_ticks =
                                    motion.landed_live_ticks.saturating_add(dt);
                            }
                        }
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
                let init_vel = inp.world_vel.unwrap_or([0.0; 3]);
                let init_speed = vec3_len(init_vel);
                let prev_sim_world_pos = inp.spawn_prev_world_pos.or_else(|| {
                    (init_speed > 1e-3).then_some([
                        inp.sim_world_pos[0] - init_vel[0] / 30.0,
                        inp.sim_world_pos[1] - init_vel[1] / 30.0,
                        inp.sim_world_pos[2] - init_vel[2] / 30.0,
                    ])
                });
                if let Some(prev_pos) = prev_sim_world_pos {
                    group.backproject_initial_prev_origin(lpgr_world_to_fixed(mesh, prev_pos));
                }
                if group.extinguished {
                    extinguished.insert(inp.key);
                }
                self.groups.insert(inp.key, (inp.desc.sprite_tag, group));
                let init_travel_dir = (init_speed > 0.25).then_some([
                    init_vel[0] / init_speed,
                    init_vel[1] / init_speed,
                    init_vel[2] / init_speed,
                ]);
                let starts_airborne = !is_initial_frame
                    && is_proj_owner
                    && (height_above_terrain > AIRBORNE_HEIGHT_THRESHOLD
                        || init_speed > AIRBORNE_SPEED_THRESHOLD);
                self.group_motion.insert(
                    inp.key,
                    DynamicLpgrMotionState {
                        cur_world_pos: inp.sim_world_pos,
                        render_world_pos: inp.render_world_pos,
                        velocity_world: init_vel,
                        speed_world: init_speed,
                        last_travel_dir: init_travel_dir,
                        total_live_ticks: 0,
                        landed: !starts_airborne,
                        had_airborne_flight: starts_airborne,
                        landed_live_ticks: 0,
                        stationary_ticks: 0,
                        fully_grown: is_initial_frame,
                    },
                );
            }
        }
        let active_keys = &self.scratch_active_keys;
        let can_detach = dt > 0;
        let next_chain_id = &mut self.next_chain_id;
        let detached_groups = &mut self.detached_groups;
        let group_motion = &mut self.group_motion;
        for (key, (sprite_tag, mut group)) in
            self.groups.extract_if(|k, _| !active_keys.contains(k))
        {
            let motion = group_motion.remove(&key);
            if enhanced_fire.is_some()
                && is_ground_fire_or_smoke_sprite(sprite_tag)
                && matches!(
                    key.0,
                    DynamicEffectOwner::Projectile(_) | DynamicEffectOwner::SkelModel(_)
                )
                && motion.is_some_and(|m| !m.landed)
            {
                continue;
            }
            if can_detach
                && !extinguished.contains(&key)
                && !group.extinguished
                && group.state != LpgrGroupState::Dead
                && (group.def.flags & LPGR_FLAG_HAS_FADE_OUT) != 0
                && (group.fade_out_ticks > 0 || (group.def.flags & LPGR_FLAG_DIES_WHEN_EMPTY) != 0)
            {
                group.begin_fade_out();
                let world_pos = m3_fixed_to_world(
                    mesh,
                    group.origin_fixed[0],
                    group.origin_fixed[1],
                    group.origin_fixed[2],
                );
                let key_seed = dynamic_lpgr_fire_seed(&key);
                let phase = (key_seed & 0x00ff_ffff) as f32 * 1e-4;
                let fully_grown = motion.is_none_or(|m| m.fully_grown);
                let live_ticks =
                    motion.and_then(|m| (!m.fully_grown).then_some(m.landed_live_ticks));
                let fireball_motion = motion.and_then(|m| {
                    m.last_travel_dir.map(|travel_dir| FireballMotion {
                        head_pos: m.render_world_pos,
                        travel_dir,
                        speed: m.speed_world,
                    })
                });
                let chain_id = *next_chain_id;
                *next_chain_id = next_chain_id.wrapping_add(1);
                detached_groups.push(DetachedLpgr {
                    chain_id,
                    chain_idx: key.3,
                    world_pos,
                    z_offset: 0.0,
                    phase,
                    fire_seed: key_seed,
                    fireball_motion,
                    live_ticks,
                    fully_grown,
                    sprite_tag,
                    group,
                    loli_tag: None,
                });
            }
        }
        self.group_motion.retain(|k, _| active_keys.contains(k));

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
            for detached in &mut self.detached_groups {
                if let Some(live) = detached.live_ticks.as_mut() {
                    *live = live.saturating_add(dt);
                }
            }
            self.detached_groups
                .retain(|d| d.group.state != LpgrGroupState::Dead);
        }

        let cam_basis = camera_basis_from_eye_target(camera_eye, camera_target);
        let fire_starts = enhanced_fire
            .as_ref()
            .map(|s| (s.ground_cards.len(), s.volumes.len(), s.sparks.len()));
        self.scratch_instances.clear();
        for (key, (spri_tag, group)) in &self.groups {
            if let Some(sink) = enhanced_fire.as_mut() {
                let spri_def = self
                    .spri_cache
                    .get(spri_tag)
                    .and_then(Option::as_ref)
                    .map(|s| &s.def);
                let key_seed = dynamic_lpgr_fire_seed(key);
                let is_proj_owner = matches!(
                    key.0,
                    DynamicEffectOwner::Projectile(_) | DynamicEffectOwner::SkelModel(_)
                );
                let ground_motion = match self.group_motion.get(key) {
                    None => GroundFireMotionState::Static,
                    Some(m) if m.fully_grown => GroundFireMotionState::Static,
                    Some(m) if is_proj_owner && !m.landed => {
                        GroundFireMotionState::Airborne(AirborneFireBrand {
                            world_pos: m.render_world_pos,
                            world_vel: m.velocity_world,
                            speed: m.speed_world,
                        })
                    }
                    Some(m) => GroundFireMotionState::Landed {
                        elapsed_ticks: m.landed_live_ticks as f32 + render_alpha.clamp(0.0, 1.0),
                        just_landed: m.had_airborne_flight,
                    },
                };
                let fireball_motion = self.group_motion.get(key).and_then(|m| {
                    m.last_travel_dir.map(|travel_dir| FireballMotion {
                        head_pos: m.render_world_pos,
                        travel_dir,
                        speed: m.speed_world,
                    })
                });
                if collect_lpgr_enhanced_fire(
                    *spri_tag,
                    group,
                    spri_def,
                    mesh,
                    render_alpha,
                    sink.t_sec,
                    key_seed,
                    ground_motion,
                    fireball_motion,
                    sink.ground_cards,
                    sink.volumes,
                    sink.sparks,
                ) {
                    continue;
                }
            }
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
            if let Some(sink) = enhanced_fire.as_mut() {
                let spri_def = self
                    .spri_cache
                    .get(&detached.sprite_tag)
                    .and_then(Option::as_ref)
                    .map(|s| &s.def);
                let ground_motion = if detached.fully_grown {
                    GroundFireMotionState::Static
                } else if let Some(live) = detached.live_ticks {
                    GroundFireMotionState::Landed {
                        elapsed_ticks: live as f32 + render_alpha.clamp(0.0, 1.0),
                        just_landed: false,
                    }
                } else {
                    GroundFireMotionState::Landed {
                        elapsed_ticks: (detached.group.total_ticks as f32
                            - (1.0 - render_alpha.clamp(0.0, 1.0)))
                        .max(0.0),
                        just_landed: false,
                    }
                };
                if collect_lpgr_enhanced_fire(
                    detached.sprite_tag,
                    &detached.group,
                    spri_def,
                    mesh,
                    render_alpha,
                    sink.t_sec,
                    detached.fire_seed,
                    ground_motion,
                    detached.fireball_motion,
                    sink.ground_cards,
                    sink.volumes,
                    sink.sparks,
                ) {
                    continue;
                }
            }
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
        self.cached_fire_ground_cards.clear();
        self.cached_fire_volumes.clear();
        self.cached_fire_sparks.clear();
        if let (Some(sink), Some((cs, vs, ss))) = (enhanced_fire.as_ref(), fire_starts) {
            self.cached_fire_ground_cards
                .extend_from_slice(&sink.ground_cards[cs..]);
            self.cached_fire_volumes
                .extend_from_slice(&sink.volumes[vs..]);
            self.cached_fire_sparks
                .extend_from_slice(&sink.sparks[ss..]);
        }
        self.last_render_key = Some(DynamicEffectsRenderKey {
            state_revision: self.state_revision,
            ..render_key
        });
        #[cfg(test)]
        {
            self.upload_count = self.upload_count.wrapping_add(1);
        }
    }
}
