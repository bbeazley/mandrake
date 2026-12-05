use mandrake_m3_render::{
    LocalRng, LpgrDef, LpgrGroup, LpgrGroupState, M3_BILLBOARD_FLAG_PREMULT_ADDITIVE, SpriDef,
};
use mandrake_render::{BillboardRenderer, TextureAtlas, create_atlas_from_images_with_offsets};
use mandrake_view::billboard::BillboardInstance;

use super::super::map::{M3Map, tag_data};
use super::*;

pub(super) const M3_WEATHER_BOX_CELLS: f32 = 32.0;
pub(super) const M3_WEATHER_MAX_SPLASHES: usize = 96;

pub(in crate::m3) fn effective_weather_density_at(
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
pub(in crate::m3) fn effective_weather_density(
    clock_density: Option<u16>,
    density_mult: i16,
) -> u16 {
    effective_weather_density_at(clock_density, density_mult, [0x100; 4], (0, 0), (0, 0))
}

pub(super) fn parse_weather_spatial_density(part_raw: &[u8]) -> [i16; 4] {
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

pub(in crate::m3) fn target_weather_count(def_count: i16, eff_density: u16) -> usize {
    ((i32::from(def_count.max(0)) * i32::from(eff_density)) >> 16).max(0) as usize
}

pub(in crate::m3) struct M3WeatherSplashEmitter {
    pub(in crate::m3) desc: LpgrEmitterDesc,
    pub(in crate::m3) spri: CachedSpri,
    pub(in crate::m3) groups: Vec<LpgrGroup>,
    pub(in crate::m3) rng: LocalRng,
    pub(in crate::m3) last_tick: Option<u32>,
}

#[derive(Clone, Copy)]
pub(in crate::m3) struct WeatherParticleSeed {
    rx: f32,
    rz: f32,
    ry: f32,
    rvx: f32,
    rvz: f32,
    rvy: f32,
    anim_phase: f32,
}

impl WeatherParticleSeed {
    pub(super) fn from_index(i: usize) -> Self {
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct WeatherRainDirtyKey {
    sim_tick: u32,
    alpha_bits: u32,
    eye_bits: [u32; 3],
    target_bits: [u32; 3],
    clock_density: Option<u16>,
    density_mult: i16,
    wind: [i32; 3],
}

pub(in crate::m3) struct M3WeatherRain {
    pub(in crate::m3) atlas: TextureAtlas,
    pub(in crate::m3) def: crate::particles::ParticleDefinition,
    pub(in crate::m3) spatial_density: [i16; 4],
    pub(in crate::m3) spri: CachedSpri,
    pub(in crate::m3) spri_total_dur: f32,
    pub(in crate::m3) splash: Option<M3WeatherSplashEmitter>,
    pub(in crate::m3) particle_seeds: Vec<WeatherParticleSeed>,
    pub(in crate::m3) instances_buf: DynamicBillboardBuffer,
    pub(in crate::m3) scratch_instances: Vec<BillboardInstance>,
    pub(super) last_update_key: Option<WeatherRainDirtyKey>,
    #[cfg(test)]
    pub(super) upload_count: u64,
}

pub(super) struct WeatherSpriSample {
    frame_idx: usize,
    size: [f32; 2],
    anchor: [f32; 2],
    color: [f32; 4],
    rot_rad: f32,
}

pub(super) fn weather_spri_total_dur(spri: &CachedSpri) -> f32 {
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

pub(super) fn sample_spri_weather_frame(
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

pub(super) fn normalize_weather_splash_spri(spri: &mut SpriDef, lpgr: &LpgrDef) {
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

pub(super) fn cell_has_open_water(cell: &mandrake_tag::Myth2Cell) -> bool {
    (cell.flags & 0x4000) == 0
        && (cell.flags & 0x1800) != 0
        && cell.media_height > cell.physical_height
}

impl M3WeatherRain {
    pub(in crate::m3) fn new(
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
            last_update_key: None,
            #[cfg(test)]
            upload_count: 0,
        })
    }

    pub(in crate::m3) fn is_snow(&self) -> bool {
        self.spri
            .def
            .layers
            .first()
            .is_some_and(|l| l.base_size[0] > 0.0 && l.base_size[1] <= l.base_size[0] * 1.5)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::m3) fn update(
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
        let alpha_clamped = render_alpha.clamp(0.0, 1.0);
        let dirty_key = WeatherRainDirtyKey {
            sim_tick,
            alpha_bits: alpha_clamped.to_bits(),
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
            clock_density,
            density_mult,
            wind,
        };
        if self.last_update_key == Some(dirty_key) {
            return;
        }
        self.last_update_key = Some(dirty_key);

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
            self.scratch_instances.push(
                BillboardInstance {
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
                }
                .with_layer(frame.layer)
                .with_atlas_shard(frame.shard),
            );
        }

        self.update_splashes(mesh, camera_target, sim_tick, render_alpha, eff_density);

        let _ = billboard_renderer;
        self.instances_buf
            .upload(device, queue, &self.scratch_instances);
        #[cfg(test)]
        {
            self.upload_count = self.upload_count.wrapping_add(1);
        }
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
