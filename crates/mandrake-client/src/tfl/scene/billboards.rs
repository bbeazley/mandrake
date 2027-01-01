use mandrake_view::billboard::BillboardInstance;
use mandrake_view::camera::Camera;
use mandrake_view::projectile::EngineViewRows;

use crate::object_sprites::{DrawnObject, ObjectDraw, ObjectFrame, SurfaceReflection, object_draw};
use crate::overlays::{
    TflFrameStyle, band_rectangle_overlays, facing_arrows_at, tfl_selection_overlays,
};
use crate::tfl_game::FrameTime;
use crate::tfl_objects::{TflObjectSprites, TflSprites};
use crate::world_assembly::{ObjectRule, WorldLists};

use super::cull::{TflViewFrustum, object_in_view};
use super::{RULES, TflScene, reflection_ripple, world_frame};

impl TflScene {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_drawn_billboards(
        &mut self,
        has_replay: bool,
        eye: (i32, i32),
        axes: ([f32; 3], [f32; 3], [f32; 3]),
        rows: &EngineViewRows,
        time: u32,
        frame_time: FrameTime,
        cull_region_ver: u64,
        cull_frustum: Option<TflViewFrustum>,
        sun_caster_xz: Option<([f32; 2], [f32; 2])>,
    ) {
        let cull_region = cull_frustum
            .and_then(|_| self.caches.view_region.get_by_version(cull_region_ver))
            .map(|e| &e.region);

        let draw_one = |sprites: &TflSprites,
                        atlas: &mandrake_render::TextureAtlas,
                        ripple_waves: Option<&crate::tfl_landscape::Waves>,
                        reflection_tint: [u8; 8],
                        o: &DrawnObject,
                        rule: ObjectRule,
                        still: bool|
         -> Option<(
            i32,
            BillboardInstance,
            Option<BillboardInstance>,
            ObjectRule,
        )> {
            let reflection = (rule.reflected && !rule.surface_only).then(|| SurfaceReflection {
                surface: 0,
                clip: rule.in_water,
                tint: reflection_tint,
                ripple: reflection_ripple(ripple_waves, frame_time, o, still),
            });
            let frame = ObjectFrame {
                sprites: &TflObjectSprites {
                    sprites,
                    atlas,
                    reflection,
                },
                camera_ground: eye,
                axes,
                tick: time as i32,
                local_time: 0,
                stopped: false,
            };
            let ObjectDraw {
                own: Some(own),
                reflection,
                ..
            } = object_draw(o, &frame, rows)?
            else {
                return None;
            };
            Some((o.object, own, reflection, rule))
        };

        let draw_shadow_only = |sprites: &TflSprites,
                                atlas: &mandrake_render::TextureAtlas,
                                o: &DrawnObject|
         -> Option<BillboardInstance> {
            let frame = ObjectFrame {
                sprites: &TflObjectSprites {
                    sprites,
                    atlas,
                    reflection: None,
                },
                camera_ground: eye,
                axes,
                tick: time as i32,
                local_time: 0,
                stopped: false,
            };
            let ObjectDraw { own: Some(own), .. } = object_draw(o, &frame, rows)? else {
                return None;
            };
            mandrake_render::is_sun_shadow_caster_billboard(&own).then_some(own)
        };

        self.sun_shadow_casters.clear();
        self.scratch.dynamic_drawn.clear();
        for (o, rule, still) in &self.scratch.dynamic_objects {
            if let (Some(reg), Some(frustum)) = (cull_region, cull_frustum)
                && !object_in_view(
                    reg,
                    &frustum,
                    o,
                    rule.reflected,
                    self.sprites.cull_bounds(o.collection, o.sequence),
                    0.0,
                )
            {
                if let Some((cmin, cmax)) = sun_caster_xz
                    && rule.own
                    && !rule.half
                    && o.position[0] >= cmin[0]
                    && o.position[0] <= cmax[0]
                    && o.position[2] >= cmin[1]
                    && o.position[2] <= cmax[1]
                    && let Some(own) = draw_shadow_only(&self.sprites, &self.atlas, o)
                {
                    self.sun_shadow_casters.push(own);
                }
                continue;
            }
            if let Some(item) = draw_one(
                &self.sprites,
                &self.atlas,
                self.ripple.as_ref(),
                self.reflection_tint,
                o,
                *rule,
                *still,
            ) {
                self.scratch.dynamic_drawn.push(item);
            }
        }

        self.drawn.clear();
        if has_replay {
            let static_key = (self.caches.tick.version, cull_region_ver, self.atlas_images);
            if self.caches.tick.visible_static_key != Some(static_key) {
                self.caches.tick.visible_static_drawn.clear();
                self.caches.tick.rippling_static_indices.clear();
                let has_ripple = self.ripple.is_some();
                for (idx, s) in self.caches.tick.static_objects.iter().enumerate() {
                    if let (Some(reg), Some(frustum)) = (cull_region, cull_frustum)
                        && !object_in_view(
                            reg,
                            &frustum,
                            &s.drawn,
                            s.rule.reflected,
                            self.sprites
                                .cull_bounds(s.drawn.collection, s.drawn.sequence),
                            0.0,
                        )
                    {
                        continue;
                    }
                    if has_ripple && s.rule.reflected && !s.rule.surface_only && s.still {
                        self.caches.tick.rippling_static_indices.push(idx);
                        continue;
                    }
                    if let Some(item) = draw_one(
                        &self.sprites,
                        &self.atlas,
                        None,
                        self.reflection_tint,
                        &s.drawn,
                        s.rule,
                        s.still,
                    ) {
                        self.caches.tick.visible_static_drawn.push(item);
                    }
                }
                self.caches.tick.visible_static_key = Some(static_key);
            }

            if let (Some(xz), Some(reg), Some(frustum)) = (sun_caster_xz, cull_region, cull_frustum)
            {
                let (quant_key, (qmin, qmax)) = crate::world_assembly::quantize_caster_xz(xz);
                let rect_key = (self.caches.tick.version, quant_key);
                if self.caches.tick.offscreen_sun_rect_key != Some(rect_key) {
                    self.caches.tick.static_caster_grid.collect_xz_indices(
                        self.cells,
                        qmin,
                        qmax,
                        &mut self.caches.tick.offscreen_sun_rect_indices,
                    );
                    self.caches.tick.offscreen_sun_rect_key = Some(rect_key);
                }
                let off_key = (
                    self.caches.tick.version,
                    cull_region_ver,
                    self.atlas_images,
                    quant_key,
                );
                if self.caches.tick.offscreen_sun_static_key != Some(off_key) {
                    self.caches.tick.offscreen_sun_static_drawn.clear();
                    for &idx in &self.caches.tick.offscreen_sun_rect_indices {
                        let s = &self.caches.tick.static_objects[idx as usize];
                        if !s.rule.own
                            || s.rule.half
                            || s.drawn.position[0] < qmin[0]
                            || s.drawn.position[0] > qmax[0]
                            || s.drawn.position[2] < qmin[1]
                            || s.drawn.position[2] > qmax[1]
                        {
                            continue;
                        }
                        if object_in_view(
                            reg,
                            &frustum,
                            &s.drawn,
                            s.rule.reflected,
                            self.sprites
                                .cull_bounds(s.drawn.collection, s.drawn.sequence),
                            0.0,
                        ) {
                            continue;
                        }
                        if let Some(own) = draw_shadow_only(&self.sprites, &self.atlas, &s.drawn) {
                            self.caches.tick.offscreen_sun_static_drawn.push(own);
                        }
                    }
                    self.caches.tick.offscreen_sun_static_key = Some(off_key);
                }
                self.sun_shadow_casters
                    .extend_from_slice(&self.caches.tick.offscreen_sun_static_drawn);
            }

            self.scratch.rippling_drawn.clear();
            for &idx in &self.caches.tick.rippling_static_indices {
                let s = &self.caches.tick.static_objects[idx];
                if let Some(item) = draw_one(
                    &self.sprites,
                    &self.atlas,
                    self.ripple.as_ref(),
                    self.reflection_tint,
                    &s.drawn,
                    s.rule,
                    s.still,
                ) {
                    self.scratch.rippling_drawn.push(item);
                }
            }

            let a = &self.caches.tick.visible_static_drawn;
            let b = &self.scratch.dynamic_drawn;
            let c = &self.scratch.rippling_drawn;
            self.drawn
                .reserve(a.len() + b.len() + c.len() + self.scratch.local_ground.len());
            if c.is_empty() {
                let (mut ia, mut ib) = (0usize, 0usize);
                while ia < a.len() && ib < b.len() {
                    if a[ia].0 <= b[ib].0 {
                        self.drawn.push((a[ia].1, a[ia].2, a[ia].3));
                        ia += 1;
                    } else {
                        self.drawn.push((b[ib].1, b[ib].2, b[ib].3));
                        ib += 1;
                    }
                }
                while ia < a.len() {
                    self.drawn.push((a[ia].1, a[ia].2, a[ia].3));
                    ia += 1;
                }
                while ib < b.len() {
                    self.drawn.push((b[ib].1, b[ib].2, b[ib].3));
                    ib += 1;
                }
            } else {
                let (mut ia, mut ib, mut ic) = (0usize, 0usize, 0usize);
                while ia < a.len() || ib < b.len() || ic < c.len() {
                    let ka = a.get(ia).map_or(i32::MAX, |x| x.0);
                    let kb = b.get(ib).map_or(i32::MAX, |x| x.0);
                    let kc = c.get(ic).map_or(i32::MAX, |x| x.0);
                    if ka <= kb && ka <= kc {
                        self.drawn.push((a[ia].1, a[ia].2, a[ia].3));
                        ia += 1;
                    } else if kb <= kc {
                        self.drawn.push((b[ib].1, b[ib].2, b[ib].3));
                        ib += 1;
                    } else {
                        self.drawn.push((c[ic].1, c[ic].2, c[ic].3));
                        ic += 1;
                    }
                }
            }
        } else {
            self.drawn
                .reserve(self.scratch.dynamic_drawn.len() + self.scratch.local_ground.len());
            for item in &self.scratch.dynamic_drawn {
                self.drawn.push((item.1, item.2, item.3));
            }
        }

        for (o, rule) in &self.scratch.local_ground {
            if let Some(item) = draw_one(
                &self.sprites,
                &self.atlas,
                self.ripple.as_ref(),
                self.reflection_tint,
                o,
                *rule,
                true,
            ) {
                self.drawn.push((item.1, item.2, item.3));
            }
        }
    }

    pub(super) fn lists(&mut self, camera: &Camera, size: (u32, u32)) -> WorldLists {
        let mut lists = WorldLists {
            objects: Vec::with_capacity(self.drawn.len()),
            ..Default::default()
        };
        for &(b, reflection, rule) in &self.drawn {
            rule.billboards(RULES, b, reflection, &mut lists.objects);
        }
        if !self.sun_shadow_casters.is_empty() {
            lists
                .sun_shadow_casters
                .extend_from_slice(&self.sun_shadow_casters);
        }
        self.view_size = size;
        self.render_size = size;
        lists.lightning = self.bolts.billboards(
            camera,
            size,
            &self.atlas,
            world_frame(self.cells),
            self.reflection_tint,
        );
        if let Some(l) = self.local.as_ref() {
            lists.local_projectiles = l.billboards(
                camera,
                &self.atlas,
                world_frame(self.cells),
                self.reflection_tint,
            );
        }
        if self.weather.is_some() {
            let entry = self.caches.view_region.resolve(
                camera,
                size,
                (0, 0),
                self.cells,
                self.caches.ground_version,
                &self.cell_flags,
            );
            if let Some(w) = self.weather.as_ref() {
                lists.particles =
                    w.billboards_in(camera, &entry.view, &entry.region, self.cells, &self.atlas);
            }
        }
        if let Some(colors) = self.interface_colors.as_ref() {
            for f in &self.framed {
                lists.overlays.extend(tfl_selection_overlays(
                    f.position,
                    f.bounds,
                    f.flipped,
                    f.monster,
                    TflFrameStyle {
                        hovered_only: f.hovered_only,
                        frame: f.frame,
                        thick: self.look.view.tfl_selection_boxes,
                        submerged: f.submerged,
                    },
                    colors,
                    camera,
                    size,
                ));
            }
            if let Some(band) = self.markers.band {
                lists
                    .overlays
                    .extend(band_rectangle_overlays(band, colors, size));
            }
            if let Some(f) = self.markers.gesture.as_ref() {
                lists.overlays.extend(facing_arrows_at(
                    &f.gesture,
                    f.units.iter().copied(),
                    colors,
                ));
            }
        }
        lists
    }
}
