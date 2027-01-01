use mandrake_common::LocalRandom;
use mandrake_render::grow_atlas_from_images_with_offsets;
use mandrake_view::camera::Camera;
use mandrake_view::projectile::EngineViewRows;
use tracing::info;

use crate::object_history::FRACTION_ONE;
use crate::scenery_billboards::ObjectShadow;
use crate::tfl_game::{FrameTime, TflReplay};
use crate::tfl_local_projectiles::TflLocal;
use crate::tfl_map::TflMap;
use crate::tfl_objects::WORLD_PER_RENDER_UNIT;
use crate::world_assembly::ObjectRule;

use super::cache::{
    DynamicTickEntry, StaticTickObject, TflShadowCache, TflStaticCasterGrid, TflTickCacheKey,
};
use super::cull::{TflViewFrustum, object_in_view};
use super::ground::{OBJECT_NO_SHADOW, shadow_shape_of, tfl_ground_height_at};
use super::weather::TflWeather;
use super::{
    Framed, OBJECT_FLIPPED, RULES, TflScene, framed_of, glide, glide_allowed, in_water,
    observer_view, shared_random, world_frame,
};

fn resolve_object_rule(
    flags: u32,
    world: [i32; 3],
    sight: Option<&crate::world_view::ViewSight>,
    cells: (u32, u32),
    cell_flags: &[mandrake_tag::tfl::TflCell],
    sim: Option<&mandrake_tfl_sim::TflSim>,
    model_pick: &crate::tfl_models::ModelPick,
) -> Option<ObjectRule> {
    let [x, y, z] = world;
    let seen = match sight {
        Some(s) => RULES.sight.rule(flags, s.bits_at((x, y))),
        None => Some(true),
    };
    let (cols, rows_count) = cells;
    let (c, row_i) = (x >> 10, y >> 10);
    let cell = (c >= 0 && row_i >= 0 && (c as u32) < cols && (row_i as u32) < rows_count)
        .then(|| cell_flags.get(row_i as usize * cols as usize + c as usize))
        .flatten();
    ObjectRule::of(RULES, flags, seen, cell.map(|c| c.flags), || {
        sim.is_some_and(|s| in_water(s, cell, x, y))
    })
    .map(|rule| {
        if rule.reflected {
            rule.under_model(model_pick.height_at(x, y), z)
        } else {
            rule
        }
    })
}

fn merge_sorted_shadows(
    a: &[(i32, ObjectShadow)],
    b: &[(i32, ObjectShadow)],
    extra_capacity: usize,
) -> Vec<ObjectShadow> {
    let mut out = Vec::with_capacity(a.len() + b.len() + extra_capacity);
    let (mut ia, mut ib) = (0usize, 0usize);
    while ia < a.len() && ib < b.len() {
        if a[ia].0 <= b[ib].0 {
            out.push(a[ia].1.clone());
            ia += 1;
        } else {
            out.push(b[ib].1.clone());
            ib += 1;
        }
    }
    while ia < a.len() {
        out.push(a[ia].1.clone());
        ia += 1;
    }
    while ib < b.len() {
        out.push(b[ib].1.clone());
        ib += 1;
    }
    out
}

impl TflScene {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_changed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &TflMap,
        replay: Option<&TflReplay>,
        camera: &Camera,
        world: u64,
        fraction: i32,
    ) {
        self.poll_reloads_and_apply(queue);
        if self
            .prepared
            .as_ref()
            .is_some_and(|(w, c, f)| *w == world && c == camera && *f == fraction)
        {
            return;
        }
        self.prepare(device, queue, map, replay, camera, fraction);
        self.prepared = Some((world, camera.clone(), fraction));
    }

    pub(in crate::tfl) fn follow_ground(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        replay: Option<&TflReplay>,
    ) {
        let Some(r) = replay else {
            return;
        };
        if self.ground_tick == Some(r.tick()) {
            return;
        }
        self.ground_tick = Some(r.tick());
        let Some(cells) = r.cells().filter(|c| c.len() == self.cell_flags.len()) else {
            return;
        };
        if cells == self.cell_flags.as_slice() {
            return;
        }
        let changed = crate::tfl_landscape::changed_ground(&self.cell_flags, cells, self.cells);
        self.cell_flags.copy_from_slice(cells);
        self.caches.bump_ground_version();
        if changed.is_empty() {
            return;
        }
        info!(
            "TFL landscape: {} vertices moved at tick {}",
            changed.len(),
            r.tick()
        );
        let moved: Vec<(u32, [f32; 3])> = changed
            .iter()
            .map(|&(i, z)| (i, crate::tfl_landscape::ground_position(i, z, self.cells)))
            .collect();
        self.terrain_mesh.move_ground_vertices(queue, &moved);
        if let Some(w) = self.waves.as_mut() {
            w.set_ground(&changed);
        }
        if let Some(w) = self.water.as_mut() {
            w.follow_ground(device, queue, &self.cell_flags, &mut self.terrain_mesh);
        }
        if let Some(g) = self.ground.as_mut() {
            let vw = self.cells.0 + 1;
            for &(i, z) in &changed {
                let c = (i % vw).min(self.cells.0 - 1);
                let r = (i / vw).min(self.cells.1 - 1);
                g.deferred_tiles.expand_cell_y(
                    c,
                    r,
                    self.cells.0,
                    self.cells.1,
                    z as f32 / WORLD_PER_RENDER_UNIT,
                );
            }
        }
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &TflMap,
        replay: Option<&TflReplay>,
        camera: &Camera,
        fraction: i32,
    ) {
        let eye = self.eye_world(camera);
        let time = replay.map_or(0, TflReplay::tick);
        let frame_time = replay.map_or(FrameTime::whole(0), |r| r.time_at(fraction));
        self.follow_detail(device, queue, map);
        self.follow_water(device, queue, map);
        self.follow_ground(device, queue, replay);
        self.water_time = frame_time;
        if let Some(r) = replay {
            self.caches.live.ensure(r);
        }
        if let (Some(w), Some(r)) = (self.water.as_mut(), replay)
            && w.has_ripples()
            && let Some(sim) = r.sim()
        {
            let mut units = std::mem::take(&mut self.scratch.water_units);
            crate::world_view::tfl::units_for_water_cached_into(
                sim,
                &self.caches.live,
                r.cells_across(),
                fraction,
                &mut units,
            );
            let water_view = crate::world_view::WorldView {
                tick: r.tick(),
                engine_stopped: r.stop().is_some(),
                units,
                ..crate::world_view::WorldView::default()
            };
            w.gather(&water_view);
            self.scratch.water_units = water_view.units;
        }
        if let Some(r) = replay.filter(|_| !self.local_tried) {
            self.local_tried = true;
            self.local = TflLocal::new(map, r, &mut self.sprites, false);
        }
        if let Some(r) = replay.filter(|r| self.local.is_none() && r.has_local_group_starts()) {
            self.local = TflLocal::new(map, r, &mut self.sprites, true);
            if let Some(l) = self.local.as_mut() {
                let held = match self.ground.as_mut() {
                    Some(g) => &mut g.stains.random,
                    None => &mut self.bolts_random,
                };
                std::mem::swap(l.local.random_mut(), held);
            }
        }
        if let (Some(l), Some(r)) = (self.local.as_mut(), replay) {
            l.fixed_frames = self.fixed_frames;
            l.load_started(map, r, &mut self.sprites);
        }
        if let Some(r) = replay {
            self.paint_ground(map, r);
        }
        if let Some(w) = self.waves.as_mut() {
            w.update(queue, &mut self.terrain_mesh, frame_time);
        }
        if let Some(sim) = replay.and_then(TflReplay::sim) {
            self.models
                .follow(device, &self.model_renderer, map, sim.model_instances());
        }
        self.models
            .prepare(device, queue, &self.model_renderer, frame_time);
        self.models.sort(
            device,
            queue,
            &mut self.translucent_batch,
            &mut self.first_pass_batch,
            camera,
        );
        self.models
            .reflect(device, queue, &mut self.model_reflections, camera);

        let cull_enabled = self.render_size.0 > 0 && self.render_size.1 > 0;
        let (cull_region_ver, cull_frustum) = if cull_enabled {
            let entry = self.caches.view_region.resolve(
                camera,
                self.render_size,
                (0, 0),
                self.cells,
                self.caches.ground_version,
                &self.cell_flags,
            );
            (entry.version, Some(entry.frustum))
        } else {
            (0, None)
        };

        let cells = self.cells;
        let cell_flags = &self.cell_flags;
        let sun = self.look.lighting.as_ref().and_then(|l| l.sun);
        let sun_shadow_info = sun.map(|sun| {
            let aspect = if self.render_size.1 > 0 {
                self.render_size.0 as f32 / self.render_size.1 as f32
            } else {
                4.0 / 3.0
            };
            let sun_dir = sun.direction();
            let bounds = crate::world_assembly::compute_sun_shadow_bounds(
                camera,
                aspect,
                sun_dir,
                &self.terrain_mesh,
                |x, z| tfl_ground_height_at(cells, cell_flags, x, z),
            );
            (bounds, bounds.caster_xz_bounds(sun_dir))
        });
        self.prepared_sun_bounds = sun_shadow_info.map(|(bounds, _)| super::PreparedSunBounds {
            camera: camera.clone(),
            size: self.render_size,
            sun,
            bounds,
        });
        let sun_caster_xz = sun_shadow_info.map(|(_, xz)| xz);

        self.framed.clear();
        self.scratch.dynamic_objects.clear();
        self.scratch.dynamic_scenery_shadows.clear();
        self.scratch.dynamic_shadows.clear();
        self.scratch.local_ground.clear();

        if let Some(r) = replay {
            self.prepare_replay_objects(
                map,
                r,
                fraction,
                cull_region_ver,
                cull_frustum,
                sun_caster_xz,
            );
        } else {
            let (cols, rows) = self.cells;
            let cells = &self.cell_flags;
            let cell_at = |(x, y): (i32, i32)| {
                let (c, r) = (x >> 10, y >> 10);
                (c >= 0 && r >= 0 && (c as u32) < cols && (r as u32) < rows)
                    .then(|| cells.get(r as usize * cols as usize + c as usize))
                    .flatten()
            };
            self.scratch
                .dynamic_objects
                .reserve(self.sprites.out.sprites.len());
            for o in &self.sprites.out.sprites {
                let cell = cell_at((o.world[0], o.world[1])).map(|c| c.flags);
                let rule = ObjectRule {
                    reflected: ObjectRule::reflects(RULES, cell),
                    ..ObjectRule::PLAIN
                };
                self.scratch.dynamic_objects.push((o.clone(), rule, true));
            }
        }

        for l in &self.markers.ground {
            if let Some(o) = self
                .sprites
                .local_sprite(map, l.collection, l.sequence, l.point)
            {
                self.scratch.local_ground.push((o, ObjectRule::PLAIN));
            }
        }
        if let Some(r) = replay {
            self.follow_effects(map, r, camera, (eye, fraction));
        }
        self.grow_atlas(device, queue);

        let axes = camera.view_axes();
        let rows = EngineViewRows::from_camera_axes(axes.0, axes.1, axes.2);

        self.caches.glow_scratch.clear();
        if let (true, Some(_), Some(sim)) = (
            self.ground_glow,
            self.ground.as_ref(),
            replay.and_then(TflReplay::sim),
        ) {
            if let Some(l) = self.local.as_ref()
                && let Some(sprites) = l.sprites.as_ref().filter(|s| s.has_overlays())
            {
                let engine_eye = world_frame(self.cells)
                    .to_engine(camera.eye_position())
                    .map(|c| c as i32);
                sprites.overlays_into(
                    &l.surfaces,
                    engine_eye,
                    rows.depth,
                    &mut self.caches.glow_scratch,
                );
            }
            self.caches.glow_scratch.extend(
                self.bolts
                    .overlays(&|x, y| sim.mesh_height(x, y).map_or(0, |h| i32::from(h as i16))),
            );
        }
        if self.caches.glow_scratch != self.glow {
            std::mem::swap(&mut self.glow, &mut self.caches.glow_scratch);
            self.caches.bump_glow_version();
        }

        if self.ground.is_some() && replay.and_then(TflReplay::sim).is_some() {
            let static_ver = (
                self.caches.shadow.static_version,
                if self.scratch.dynamic_scenery_shadows.is_empty() {
                    0
                } else {
                    self.caches.shadow.dynamic_version
                },
            );
            if self.caches.applied_static_version != Some(static_ver) {
                let scenery = merge_sorted_shadows(
                    &self.caches.tick.static_scenery_shadows,
                    &self.scratch.dynamic_scenery_shadows,
                    0,
                );
                self.caches.pending_static_shadows = Some(scenery);
                self.caches.applied_static_version = Some(static_ver);
            }
            let dynamic_ver = (
                self.caches.shadow.static_version,
                self.caches.shadow.dynamic_version,
                self.caches.glow_version,
            );
            if self.caches.applied_dynamic_version != Some(dynamic_ver) {
                let mut dynamic = merge_sorted_shadows(
                    &self.caches.tick.static_unit_shadows,
                    &self.scratch.dynamic_shadows,
                    self.glow.len(),
                );
                dynamic.extend(self.glow.iter().cloned());
                self.caches.pending_dynamic_shadows = Some(dynamic);
                self.caches.applied_dynamic_version = Some(dynamic_ver);
            }
        }

        self.follow_lights(map, replay, camera);

        self.build_drawn_billboards(
            replay.is_some(),
            eye,
            axes,
            &rows,
            time,
            frame_time,
            cull_region_ver,
            cull_frustum,
            sun_caster_xz,
        );
    }

    fn prepare_replay_objects(
        &mut self,
        map: &TflMap,
        r: &TflReplay,
        fraction: i32,
        cull_region_ver: u64,
        cull_frustum: Option<TflViewFrustum>,
        sun_caster_xz: Option<([f32; 2], [f32; 2])>,
    ) {
        let tick = r.tick();
        let observer = r.observer();
        if self
            .caches
            .sight_cache
            .as_ref()
            .is_none_or(|(t, o, _)| *t != tick || *o != observer)
        {
            let computed = r
                .sim()
                .and_then(|s| crate::world_view::tfl::film_sight(s, observer));
            self.caches.sight_cache = Some((tick, observer, computed));
        }

        let interp_enabled = crate::sprite_interp::enabled();
        let glides = self.glide && interp_enabled && glide_allowed();
        let has_ground = self.ground.is_some();
        let detail = self.look.detail_shadows();
        self.caches.shadow.begin_detail(detail);

        let tick_key = TflTickCacheKey {
            live_version: self.caches.live.version(),
            ground_version: self.caches.ground_version,
            observer,
            glides,
            interp_enabled,
            has_ground,
            detail_shadows: detail,
        };

        let sim = r.sim();

        if self.caches.tick.key != Some(tick_key) {
            self.caches.tick.static_objects.clear();
            self.caches.tick.static_scenery_shadows.clear();
            self.caches.tick.static_unit_shadows.clear();
            self.caches.tick.dynamic_entries.clear();
            self.caches.tick.visible_static_key = None;
            self.caches.tick.offscreen_sun_rect_key = None;
            self.caches.tick.offscreen_sun_static_key = None;

            let mut static_shadow_slot = 0usize;
            let mut static_shadows_changed = false;
            let sight = self
                .caches
                .sight_cache
                .as_ref()
                .and_then(|(_, _, s)| s.as_ref());

            for (live_index, &(_id, ref base)) in self.caches.live.live_slice().iter().enumerate() {
                let moving_slot = self.caches.live.moving_slot(live_index);
                let obj_index = base.object as usize;
                let has_stride = glides && r.stride(obj_index).is_some();
                let is_doubled = self.sprites.is_doubled(base.collection, base.sequence);
                let decoded_state = self.sprites.has_sequence(base);
                let live_obj = sim.and_then(|s| s.objects.get(obj_index));
                let doubled_varies = if is_doubled && interp_enabled && moving_slot.is_none() {
                    let f0 = self.sprites.doubled_frame(base, live_obj, 0);
                    let f1 = self.sprites.doubled_frame(base, live_obj, FRACTION_ONE);
                    f0 != f1
                } else {
                    false
                };
                let is_dynamic = moving_slot.is_some()
                    || has_stride
                    || doubled_varies
                    || decoded_state.is_none();

                if is_dynamic {
                    self.caches.tick.dynamic_entries.push(DynamicTickEntry {
                        live_index,
                        moving_slot,
                        has_stride,
                    });
                    continue;
                }

                if decoded_state == Some(false) {
                    continue;
                }

                let Some(rule) = resolve_object_rule(
                    base.flags,
                    base.world,
                    sight,
                    self.cells,
                    &self.cell_flags,
                    sim,
                    self.models.pick(),
                ) else {
                    continue;
                };

                let mut drawn = base.clone();
                if is_doubled {
                    drawn.frame = self.sprites.doubled_frame(&drawn, live_obj, FRACTION_ONE);
                }
                let still = live_obj.is_none_or(|live| live.velocity == [0; 3]);

                if let (true, Some(sim)) = (has_ground, sim)
                    && let Some(key) = TflShadowCache::key_for(sim, &drawn, &rule)
                {
                    let sprites = &self.sprites;
                    let (shadow, changed) =
                        self.caches
                            .shadow
                            .resolve_static(static_shadow_slot, key, || {
                                shadow_shape_of(sprites, &drawn, detail)
                            });
                    static_shadow_slot += 1;
                    static_shadows_changed |= changed;
                    if let Some(s) = shadow {
                        if live_obj.is_some_and(|o| o.kind == 1) {
                            self.caches
                                .tick
                                .static_scenery_shadows
                                .push((drawn.object, s));
                        } else {
                            self.caches.tick.static_unit_shadows.push((drawn.object, s));
                        }
                    }
                }

                self.caches
                    .tick
                    .static_objects
                    .push(StaticTickObject { drawn, rule, still });
            }

            if has_ground {
                self.caches
                    .shadow
                    .finish_static(static_shadow_slot, static_shadows_changed);
            }
            self.caches.tick.static_caster_grid =
                TflStaticCasterGrid::build(&self.caches.tick.static_objects, self.cells);
            self.caches.tick.key = Some(tick_key);
            self.caches.tick.version = self.caches.tick.version.wrapping_add(1);
        }

        let sight = self
            .caches
            .sight_cache
            .as_ref()
            .and_then(|(_, _, s)| s.as_ref());
        let cells_across = r.cells_across();
        let cull_region = cull_frustum
            .and_then(|_| self.caches.view_region.get_by_version(cull_region_ver))
            .map(|e| &e.region);

        let mut dyn_shadow_slot = 0usize;
        let mut dyn_shadows_changed = false;
        self.scratch
            .dynamic_objects
            .reserve(self.caches.tick.dynamic_entries.len());

        for entry in &self.caches.tick.dynamic_entries {
            let mut drawn = self.caches.live.interpolate_one(
                entry.live_index,
                entry.moving_slot,
                cells_across,
                fraction,
            );
            let obj_index = drawn.object as usize;
            let Some(rule) = resolve_object_rule(
                drawn.flags,
                drawn.world,
                sight,
                self.cells,
                &self.cell_flags,
                sim,
                self.models.pick(),
            ) else {
                continue;
            };

            if entry.has_stride {
                glide(&mut drawn, r, fraction);
            }

            let visible = match (cull_region, cull_frustum) {
                (Some(reg), Some(frustum)) => object_in_view(
                    reg,
                    &frustum,
                    &drawn,
                    rule.reflected,
                    self.sprites.cull_bounds(drawn.collection, drawn.sequence),
                    0.0,
                ),
                _ => true,
            };

            let live_obj = sim.and_then(|s| s.objects.get(obj_index));
            let shadow_eligible = has_ground
                && sim.is_some()
                && rule.own
                && !drawn.hidden
                && drawn.sequence != 0xff
                && drawn.flags & OBJECT_NO_SHADOW == 0;
            let is_framed = !self.markers.framed.is_empty()
                && self.markers.framed.iter().any(|f| f.object == obj_index);
            let is_offscreen_sun_caster = !visible
                && rule.own
                && !rule.half
                && sun_caster_xz.is_some_and(|(cmin, cmax)| {
                    drawn.position[0] >= cmin[0]
                        && drawn.position[0] <= cmax[0]
                        && drawn.position[2] >= cmin[1]
                        && drawn.position[2] <= cmax[1]
                });

            if !visible && !shadow_eligible && !is_framed && !is_offscreen_sun_caster {
                let still = live_obj.is_none_or(|l| l.velocity == [0; 3]);
                self.scratch.dynamic_objects.push((drawn, rule, still));
                continue;
            }

            if visible || is_framed || is_offscreen_sun_caster {
                if !self.sprites.decode(map, &drawn) {
                    continue;
                }
                drawn.frame = self.sprites.doubled_frame(&drawn, live_obj, fraction);
            } else if shadow_eligible {
                if self.sprites.has_sequence(&drawn) == Some(false) {
                    continue;
                }
                if self.sprites.has_sequence(&drawn) == Some(true) {
                    drawn.frame = self.sprites.doubled_frame(&drawn, live_obj, fraction);
                }
            }

            if let (true, Some(sim)) = (shadow_eligible, sim)
                && let Some(key) = TflShadowCache::key_for(sim, &drawn, &rule)
            {
                let sprites = &mut self.sprites;
                let (shadow, changed) =
                    self.caches
                        .shadow
                        .resolve_dynamic(dyn_shadow_slot, key, || {
                            if !sprites.decode(map, &drawn) {
                                return None;
                            }
                            let mut adjusted = drawn.clone();
                            adjusted.frame = sprites.doubled_frame(&adjusted, live_obj, fraction);
                            shadow_shape_of(sprites, &adjusted, detail)
                        });
                dyn_shadow_slot += 1;
                dyn_shadows_changed |= changed;
                if let Some(s) = shadow {
                    if live_obj.is_some_and(|o| o.kind == 1) {
                        self.scratch.dynamic_scenery_shadows.push((drawn.object, s));
                    } else {
                        self.scratch.dynamic_shadows.push((drawn.object, s));
                    }
                }
            }

            let still = live_obj.is_none_or(|l| l.velocity == [0; 3]);
            self.scratch.dynamic_objects.push((drawn, rule, still));
        }

        if has_ground {
            self.caches
                .shadow
                .finish_dynamic(dyn_shadow_slot, dyn_shadows_changed);
        }

        if !self.markers.framed.is_empty()
            && let Some(sim) = sim
        {
            self.scratch.framed_ids.clear();
            self.scratch.framed_ids.extend(
                self.markers
                    .framed
                    .iter()
                    .filter(|f| f.monster)
                    .map(|f| f.object),
            );
            crate::world_view::tfl::framed_units_from_live_into(
                sim,
                self.caches.live.live_slice(),
                &self.scratch.framed_ids,
                &mut self.scratch.framed_units,
            );
            for frame in &self.markers.framed {
                let target = frame.object as i32;
                let found = self
                    .scratch
                    .dynamic_objects
                    .binary_search_by_key(&target, |(o, _, _)| o.object)
                    .ok()
                    .map(|i| {
                        let (o, rule, _) = &self.scratch.dynamic_objects[i];
                        (o.position, o.flags, *rule)
                    })
                    .or_else(|| {
                        self.caches
                            .tick
                            .static_objects
                            .binary_search_by_key(&target, |s| s.drawn.object)
                            .ok()
                            .map(|i| {
                                let s = &self.caches.tick.static_objects[i];
                                (s.drawn.position, s.drawn.flags, s.rule)
                            })
                    });
                if let Some((position, flags, rule)) = found
                    && rule.own
                    && let Some((bounds, monster)) = framed_of(&self.scratch.framed_units, r, frame)
                {
                    self.framed.push(Framed {
                        object: frame.object,
                        position,
                        bounds,
                        flipped: flags & OBJECT_FLIPPED != 0,
                        monster,
                        hovered_only: frame.hovered_only,
                        frame: frame.frame,
                        submerged: rule.in_water,
                    });
                }
            }
            self.framed.sort_by_key(|f| f.object);
        }
    }

    pub(super) fn paint_ground(&mut self, map: &TflMap, r: &TflReplay) {
        let taken = self
            .local
            .as_mut()
            .map(|l| std::mem::replace(l.local.random_mut(), LocalRandom::new(0)));
        let local = &mut self.local;
        let mut start = |before: Option<u32>, random: &mut LocalRandom| {
            if let Some(l) = local.as_mut() {
                l.start_groups(r, before, random);
            }
        };
        let back = match (self.ground.as_mut(), taken) {
            (Some(g), Some(mut random)) => {
                std::mem::swap(&mut g.stains.random, &mut random);
                g.paint(map, r, &mut start);
                std::mem::swap(&mut g.stains.random, &mut random);
                Some(random)
            }
            (Some(g), None) => {
                g.paint(map, r, &mut |_, _| {});
                None
            }
            (None, Some(mut random)) => {
                start(None, &mut random);
                Some(random)
            }
            (None, None) => None,
        };
        if let (Some(l), Some(random)) = (self.local.as_mut(), back) {
            *l.local.random_mut() = random;
        }
    }

    pub(super) fn follow_effects(
        &mut self,
        map: &TflMap,
        r: &TflReplay,
        camera: &Camera,
        (eye, fraction): ((i32, i32), i32),
    ) {
        let observer = observer_view(camera, self.cells).observer;
        let random = shared_random(&mut self.local, &mut self.ground, &mut self.bolts_random);
        if !self.weather_tried {
            self.weather_tried = true;
            self.weather = TflWeather::new(map, r, &mut self.sprites, observer, random);
        }
        if let Some(w) = self.weather.as_mut() {
            w.follow(r, observer, random);
            w.fraction = fraction;
        }
        let region = &self
            .caches
            .view_region
            .resolve(
                camera,
                self.view_size,
                (0, 0),
                self.cells,
                self.caches.ground_version,
                &self.cell_flags,
            )
            .region;
        let cols = self.cells.0 as i32;
        let wind = self
            .weather
            .as_ref()
            .and_then(|w| w.wind.as_ref())
            .map(crate::particles::LocalWind::velocity);
        let bolts = &mut self.bolts;
        let sprites = &mut self.sprites;
        let cell_flags = &self.cell_flags;
        let mut lightning = |random: &mut LocalRandom| {
            if let Some(sim) = r.sim() {
                bolts.follow(
                    map,
                    sim,
                    r.tick(),
                    region,
                    cell_flags,
                    cols,
                    sprites,
                    random,
                );
            }
        };
        if let Some(l) = self.local.as_mut() {
            let [ex, ey, ez] = camera.eye_position();
            let (_, _, forward) = camera.view_axes();
            let frame = world_frame(self.cells);
            let in_front = |w: [i32; 3]| {
                let p = frame.from_engine(w.map(|c| c as f32));
                let d = [p[0] - ex, p[1] - ey, p[2] - ez];
                d[0] * forward[0] + d[1] * forward[1] + d[2] * forward[2]
                    > 0x22 as f32 / WORLD_PER_RENDER_UNIT
            };
            l.follow(
                r,
                region,
                cell_flags,
                cols,
                eye,
                &in_front,
                wind,
                &mut lightning,
            );
            l.update_surfaces(r, cell_flags, cols, fraction);
        } else {
            match self.ground.as_mut() {
                Some(g) => lightning(&mut g.stains.random),
                None => lightning(&mut self.bolts_random),
            }
        }
    }

    pub(super) fn grow_atlas(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.sprites.take_grown(&mut self.atlas_images) {
            info!(
                "TFL: {} bitmaps; the atlas is made again",
                self.atlas_images
            );
            self.atlas = grow_atlas_from_images_with_offsets(
                device,
                queue,
                &self.billboard_renderer.texture_bind_group_layout,
                &self.atlas,
                &self.sprites.out.images,
                &self.sprites.out.offsets,
            );
            if let Some(w) = self.weather.as_mut() {
                w.sprites = None;
            }
            if let Some(l) = self.local.as_mut() {
                l.sprites = None;
            }
            self.bolts.sprites = None;
        }
        if let Some(w) = self.weather.as_mut().filter(|w| w.sprites.is_none()) {
            w.make_sprites(&self.atlas);
        }
        if let Some(l) = self.local.as_mut().filter(|l| l.sprites.is_none()) {
            l.make_sprites(&self.atlas);
        }
        if self.bolts.wants_sprites() {
            self.bolts.make_sprites(&self.atlas);
        }
    }
}
