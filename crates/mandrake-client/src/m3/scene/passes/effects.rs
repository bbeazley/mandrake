use mandrake_m3_sim::M3SimSnapshot;
use mandrake_render::PointLight;

use super::super::super::effects::{DynamicBoneEffect, DynamicEffectOwner, DynamicLpgrInput};
use super::super::super::enhanced_fire::{
    EnhancedFireSink, collect_ground_fire_cells, sort_fire_volumes_back_to_front,
    sort_ground_fire_cards_back_to_front,
};
use super::super::super::map::M3Map;
use super::super::super::ragdoll::{M3RagdollManager, PendingVisualLpgr};
use super::super::super::skmd::{
    BoneEffectTag, interpolate_projectile_transform, m3_fixed_to_world,
};
use super::super::*;

pub(super) struct EffectsUpdateParams<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) map: &'a M3Map,
    pub(super) snapshot: Option<&'a M3SimSnapshot>,
    pub(super) prev_snapshot: Option<&'a M3SimSnapshot>,
    pub(super) alpha: f32,
    pub(super) cam_eye: [f32; 3],
    pub(super) cam_target: [f32; 3],
    pub(super) cull_radius_sq: f32,
    pub(super) camera_frustum: &'a Frustum,
    pub(super) sim_tick: u32,
    pub(super) rewound: bool,
    pub(super) t_sec: f32,
    pub(super) ragdolls: Option<&'a M3RagdollManager>,
    pub(super) pending_visual_lpgrs: &'a [PendingVisualLpgr],
    pub(super) dynamic_lpgrs: &'a mut Vec<DynamicBoneEffect>,
    pub(super) candidate_lights: &'a mut Vec<(f32, PointLight)>,
}

impl M3GpuScene {
    pub(super) fn update_effects(&mut self, params: EffectsUpdateParams<'_>) {
        let EffectsUpdateParams {
            device,
            queue,
            map,
            snapshot,
            prev_snapshot,
            alpha,
            cam_eye,
            cam_target,
            cull_radius_sq,
            camera_frustum,
            sim_tick,
            rewound,
            t_sec,
            ragdolls,
            pending_visual_lpgrs,
            dynamic_lpgrs,
            candidate_lights,
        } = params;

        if rewound {
            self.extinguished_lpgrs.clear();
            self.last_lpgr_spawn_id = 0;
            self.dynamic_effects.reset();
            self.ground_fire_birth.clear();
            self.last_ground_fire_t = None;
        }
        self.last_lpgr_tick = sim_tick;

        for ev in pending_visual_lpgrs {
            let owner_color = self
                .resolve_unit_team_colors(&map.archive, ev.unit_tag, ev.team_colors)
                .0;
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
            for ev in &snap.lpgr_spawns {
                if ev.id <= self.last_lpgr_spawn_id {
                    continue;
                }
                self.last_lpgr_spawn_id = ev.id;
                let world_pos = m3_fixed_to_world(&map.mesh.mesh, ev.x, ev.y, ev.z);
                let owner_color = self
                    .resolve_unit_team_colors(&map.archive, ev.unit_tag, ev.team_colors)
                    .0;
                let chain =
                    std::sync::Arc::clone(self.lpgr_cache.entry(ev.lpgr_tag).or_insert_with(
                        || std::sync::Arc::new(walk_lpgr_chain(&map.archive, ev.lpgr_tag)),
                    ));
                let seed = self.next_detached_seed;
                self.next_detached_seed = self.next_detached_seed.wrapping_add(1);
                let target_bounds =
                    ev.target_bounds
                        .map(|tb| mandrake_view::m3::LpgrTargetBounds {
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
            for (proj_idx, p) in snap.projectiles.iter().enumerate() {
                let Some(lpgr_tag) = self.resolve_proj_contrail_lpgr(&map.archive, p.proj_tag)
                else {
                    continue;
                };
                let prev_p = interp_prev.and_then(|ps| {
                    let &pi = self.prev_proj_lookup.get(&p.object_index)?;
                    ps.projectiles.get(pi).filter(|pp| {
                        pp.proj_tag == p.proj_tag && pp.object_generation == p.object_generation
                    })
                });
                let tumbler_pos = ragdolls
                    .and_then(|rm| rm.sim_gib_tumbler_pos((p.object_index, p.object_generation)));
                let render_world_pos = tumbler_pos.unwrap_or_else(|| {
                    interpolate_projectile_transform(&map.mesh.mesh, prev_p, p, alpha).pos
                });
                let sim_world_pos =
                    tumbler_pos.unwrap_or_else(|| m3_fixed_to_world(&map.mesh.mesh, p.x, p.y, p.z));
                let spawn_prev_world_pos = if tumbler_pos.is_none()
                    && prev_p.is_none()
                    && (p.vx != 0 || p.vy != 0 || p.vz != 0)
                {
                    Some(interpolate_projectile_transform(&map.mesh.mesh, None, p, 0.0).pos)
                } else {
                    None
                };
                let dx = render_world_pos[0] - cam_target[0];
                let dz = render_world_pos[2] - cam_target[2];
                if dx * dx + dz * dz <= cull_radius_sq {
                    let (pcol, _) =
                        self.resolve_unit_team_colors(&map.archive, p.unit_tag, p.team_colors);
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
                    let world_vel = Some([
                        -(f32::from(p.vx) / 512.0) * 30.0,
                        (f32::from(p.vz) / 512.0) * 30.0,
                        (f32::from(p.vy) / 512.0) * 30.0,
                    ]);
                    dynamic_lpgrs.push(DynamicBoneEffect {
                        owner: contrail_owner,
                        slot: 0x2000,
                        render_world_pos,
                        sim_world_pos,
                        spawn_prev_world_pos,
                        world_vel,
                        tag: BoneEffectTag::Lpgr(lpgr_tag),
                        phase: (contrail_seed as f32) * 1.37 + 0.19,
                        owner_color: pcol,
                    });
                }
            }
        }

        let mut dynamic_emitters = std::mem::take(&mut self.scratch_dynamic_emitters);
        dynamic_emitters.clear();
        let mut lpgr_lights = std::mem::take(&mut self.scratch_lpgr_lights);
        lpgr_lights.clear();
        for eff in dynamic_lpgrs.drain(..) {
            let render_pos = eff.render_world_pos;
            let world_vel = eff.world_vel;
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
                            pos: [render_pos[0], render_pos[1], render_pos[2], lp.radius_cells],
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
                            render_world_pos: render_pos,
                            sim_world_pos: eff.sim_world_pos,
                            spawn_prev_world_pos: eff.spawn_prev_world_pos,
                            world_vel,
                            desc,
                            phase,
                            owner_color,
                        });
                    }
                    if !chain.lights.is_empty() {
                        let z_offset = chain.z_offset;
                        lpgr_lights.push((
                            (eff.owner, lpgr_tag, eff.slot),
                            render_pos,
                            z_offset,
                            phase,
                            chain,
                        ));
                    }
                }
            }
        }

        let fire_enabled = self.enhanced_fire.is_some();
        let mut fire_ground_cards = std::mem::take(&mut self.scratch_fire_ground_cards);
        let mut fire_vols = std::mem::take(&mut self.scratch_fire_volumes);
        let mut fire_sparks = std::mem::take(&mut self.scratch_fire_sparks);
        fire_ground_cards.clear();
        fire_vols.clear();
        fire_sparks.clear();

        self.dynamic_effects.update_with_fire(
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
            fire_enabled.then_some(EnhancedFireSink {
                ground_cards: &mut fire_ground_cards,
                volumes: &mut fire_vols,
                sparks: &mut fire_sparks,
                t_sec,
            }),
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
                effects.update_with_fire(
                    device,
                    queue,
                    &mut self.billboard_renderer,
                    &map.mesh.mesh,
                    sim_tick,
                    alpha,
                    cam_target,
                    cull_radius_sq,
                    fire_enabled.then_some(EnhancedFireSink {
                        ground_cards: &mut fire_ground_cards,
                        volumes: &mut fire_vols,
                        sparks: &mut fire_sparks,
                        t_sec,
                    }),
                );
            }
        }
        if let Some(snap) = snapshot {
            let proj_interp_prev = if alpha < 0.9999 { prev_snapshot } else { None };
            if let Some(ps) = proj_interp_prev {
                let lookup_key = (ps.tick, ps.projectiles.len());
                if self.prev_proj_lookup_key != Some(lookup_key) {
                    self.prev_proj_lookup.clear();
                    for (pi, pp) in ps.projectiles.iter().enumerate() {
                        self.prev_proj_lookup.insert(pp.object_index, pi);
                    }
                    self.prev_proj_lookup_key = Some(lookup_key);
                }
            }
            self.proj_sprites.update_with_contrail_scratch(
                device,
                queue,
                &mut self.billboard_renderer,
                map,
                snap,
                proj_interp_prev,
                &self.prev_proj_lookup,
                alpha,
                cam_eye,
                cam_target,
                cull_radius_sq,
                Some(camera_frustum),
                fire_enabled.then_some(EnhancedFireSink {
                    ground_cards: &mut fire_ground_cards,
                    volumes: &mut fire_vols,
                    sparks: &mut fire_sparks,
                    t_sec,
                }),
                &mut self.contrail_scratch,
            );
        }
        if fire_enabled {
            if let Some(snap) = snapshot {
                collect_ground_fire_cells(
                    &map.mesh.mesh,
                    &snap.fire_cells,
                    cam_target,
                    cull_radius_sq,
                    sim_tick,
                    t_sec,
                    &mut self.ground_fire_birth,
                    &mut self.ground_fire_stamp,
                    &mut self.last_ground_fire_t,
                    &mut fire_ground_cards,
                    &mut fire_sparks,
                );
            }
            sort_ground_fire_cards_back_to_front(&mut fire_ground_cards, cam_eye);
            sort_fire_volumes_back_to_front(&mut fire_vols, cam_eye);
        }
        self.scratch_fire_ground_cards = fire_ground_cards;
        self.scratch_fire_volumes = fire_vols;
        self.scratch_fire_sparks = fire_sparks;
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
}
