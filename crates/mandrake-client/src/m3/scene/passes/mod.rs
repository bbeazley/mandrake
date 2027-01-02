use mandrake_common::FourCC;
use mandrake_m3_render::{M3GroundMarkerDraw, M3SelectionTeamKind, M3SelectionUnitDraw};
use mandrake_m3_sim::M3SimSnapshot;
use mandrake_render::{PointLight, SceneUniforms};
use mandrake_tag::m3::TxstTag;

use crate::m3_hud::M3HudState;

use super::super::map::{M3Map, tag_data};
use super::super::picking::monster_is_hidden_submerged_enemy;
use super::super::skmd::m3_fixed_to_world;
use super::*;

mod effects;
mod frame;

pub(super) struct SelectionRingsUpdateParams<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) map: &'a M3Map,
    pub(super) snapshot: Option<&'a M3SimSnapshot>,
    pub(super) hud_state: &'a M3HudState,
    pub(super) ground_markers: &'a [M3GroundMarkerDraw],
    pub(super) camera_yaw: f32,
    pub(super) t_sec: f32,
}

impl M3GpuScene {
    pub(in crate::m3) fn reset_transient_vfx(&mut self) {
        self.extinguished_lpgrs.clear();
        self.last_lpgr_spawn_id = 0;
        self.dynamic_effects.reset();
        self.explosion_tracker.reset();
        self.ground_fire_birth.clear();
        self.last_ground_fire_t = None;
        self.footprint_tracker = M3FootprintTracker::default();
        if let Some(lightning) = self.lightning.as_mut() {
            lightning.clear();
        }
    }

    pub(in crate::m3) fn reset_for_rewind(&mut self, queue: &wgpu::Queue, map: &M3Map) {
        self.reset_transient_vfx();
        self.painted_blood_marks = 0;
        self.painted_ground_stains = 0;
        if self.terrain_stains.is_some()
            && let Some(tex) = self.landscape_tex.as_ref()
            && let Some(txst_id) = map.mesh.terrain_txst
            && let Some(raw) = tag_data(&map.archive, b"txst", txst_id)
            && let Ok(txst) = TxstTag::from_bytes(&raw)
            && let Some((w, h, rgba)) = build_m3_landscape_rgba(&map.mesh.mesh, &txst, None)
        {
            tex.write_region(
                queue,
                mandrake_view::landscape::PixelRect {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                },
                &rgba,
            );
            self.terrain_stains = Some(M3TerrainStainSurface::new(
                w,
                h,
                map.mesh.mesh.cell_width,
                map.mesh.mesh.cell_height,
                rgba,
            ));
        }
    }

    pub(in crate::m3) fn paint_stains(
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

    pub(in crate::m3) fn update_footprints(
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

    pub(super) fn collect_base_lights(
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

    pub(super) fn update_lights(
        &mut self,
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
        self.scratch_active_lights.clear();
        for (_, pl) in candidate_lights.drain(..) {
            if self.scratch_active_lights.len() >= mandrake_m3_render::model::M3_MAX_LOCAL_LIGHTS {
                break;
            }
            let duplicate = self.scratch_active_lights.iter().any(|existing| {
                (existing.pos[0] - pl.pos[0]).abs() < 0.05
                    && (existing.pos[1] - pl.pos[1]).abs() < 0.05
                    && (existing.pos[2] - pl.pos[2]).abs() < 0.05
                    && (existing.pos[3] - pl.pos[3]).abs() < 0.05
            });
            if duplicate {
                continue;
            }
            self.scratch_active_lights.push(pl);
        }
        let lights_changed = self.scratch_active_lights.len() != self.uploaded_local_lights.len()
            || self
                .scratch_active_lights
                .iter()
                .zip(self.uploaded_local_lights.iter())
                .any(|(a, b)| {
                    a.pos.map(f32::to_bits) != b.pos.map(f32::to_bits)
                        || a.color.map(f32::to_bits) != b.color.map(f32::to_bits)
                });
        if lights_changed {
            self.m3_model_renderer
                .update_local_lights(queue, &self.scratch_active_lights);
            if let Some(detail) = self.m3_detail.as_ref() {
                detail.update_local_lights(queue, &self.scratch_active_lights);
            }
            self.uploaded_local_lights.clear();
            self.uploaded_local_lights
                .extend_from_slice(&self.scratch_active_lights);
            #[cfg(test)]
            {
                self.local_lights_upload_count = self.local_lights_upload_count.wrapping_add(1);
            }
        }
        let scene_light_count = self
            .scratch_active_lights
            .len()
            .min(mandrake_render::MAX_LIGHTS);
        if scene_light_count > 0 {
            uniforms.lights[..scene_light_count]
                .copy_from_slice(&self.scratch_active_lights[..scene_light_count]);
            uniforms.ambient_tint = [1.0, 1.0, 1.0, 1.0];
            uniforms.light_params[0] = scene_light_count as u32;
        }
        self.terrain_renderer.update_uniforms(queue, uniforms);
    }

    pub(in crate::m3) fn set_target_object_highlight(
        &mut self,
        highlight: Option<M3SelectionUnitDraw>,
    ) {
        self.target_object_highlight = highlight;
    }

    pub(in crate::m3) fn set_show_all_status_bars(&mut self, show: bool) {
        self.show_all_status_bars = show;
    }

    pub(super) fn selection_bounds_for_unit(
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

    pub(super) fn update_selection_rings(&mut self, params: SelectionRingsUpdateParams<'_>) {
        let SelectionRingsUpdateParams {
            device,
            queue,
            map,
            snapshot,
            hud_state,
            ground_markers,
            camera_yaw,
            t_sec,
        } = params;
        if let Some(gm) = self.ground_markers.as_mut() {
            gm.update(device, queue, &map.mesh.mesh, ground_markers);
        }
        if self.selection_rings.is_some() {
            let any_unit_ring = self.show_all_status_bars
                || hud_state.units.iter().any(|u| u.selected || u.hovered);
            self.scratch_selection_units.clear();
            if any_unit_ring {
                let local_team = hud_state.local_team;
                let vis_team = if hud_state.observer_minimap {
                    -1
                } else {
                    local_team
                };
                let is_mp = hud_state.is_multiplayer;
                self.scratch_unit_selection_extras.clear();
                if let Some(snap) = snapshot {
                    self.scratch_unit_selection_extras.extend(
                        snap.monsters
                            .iter()
                            .filter(|m| m.active && !monster_is_hidden_submerged_enemy(m, vis_team))
                            .map(|m| UnitSelectionExtra {
                                mana_fraction: m.mana_fraction,
                                floats: m.floats,
                                alive: m.alive,
                                skmd_tag: m.skmd_tag,
                                skmd_part: m.skmd_part,
                            }),
                    );
                }
                let extras_aligned =
                    self.scratch_unit_selection_extras.len() == hud_state.units.len();
                for (idx, u) in hud_state.units.iter().enumerate() {
                    if u.is_ambient || (vis_team >= 0 && u.submerged && u.team != vis_team) {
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
                        && (vis_team < 0 || u.team == local_team)
                        && extra.alive
                        && u.health_fraction > 0.0;
                    if !(u.selected || u.hovered || show_status_bars) {
                        continue;
                    }
                    let team_kind = if local_team >= 0 && u.team == local_team {
                        if u.controllable {
                            M3SelectionTeamKind::ControllableAlly
                        } else {
                            M3SelectionTeamKind::UncontrollableAlly
                        }
                    } else if is_mp {
                        if hud_state.is_allied_with_local(u.team) {
                            M3SelectionTeamKind::UncontrollableAlly
                        } else {
                            M3SelectionTeamKind::Enemy
                        }
                    } else {
                        match u.team {
                            1 => M3SelectionTeamKind::Enemy,
                            _ => M3SelectionTeamKind::UncontrollableAlly,
                        }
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
            }
            if let Some(hl) = self.target_object_highlight {
                self.scratch_selection_units.push(hl);
            }
            if let Some(sr) = self.selection_rings.as_mut()
                && (!self.scratch_selection_units.is_empty() || sr.has_vertices())
            {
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
}
