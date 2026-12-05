use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_m3_render::{
    M3GroundMarkerDraw, M3LightningBoltDraw, M3LightningDef, M3LightningRenderer,
    M3LightningTextureSlot,
};
use mandrake_m3_sim::{M3LightningSnapshot, M3SimSnapshot};
use mandrake_tag::TagArchive;

use super::super::map::tag_data;
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(in crate::m3) enum M3GroundMarkerKind {
    Destination = 0,
    Waypoint = 1,
    Attack = 2,
    Impassable = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::m3) struct M3TimedGroundMarker {
    pub(in crate::m3) kind: M3GroundMarkerKind,
    pub(in crate::m3) fixed_xy: [i32; 2],
    pub(in crate::m3) start_tick: u32,
}

#[derive(Debug, Default)]
pub(in crate::m3) struct M3GroundMarkers {
    pub(in crate::m3) timed: Vec<M3TimedGroundMarker>,
    pub(in crate::m3) preview: Vec<(M3GroundMarkerKind, [i32; 2])>,
}

impl M3GroundMarkers {
    pub(in crate::m3) fn spawn_timed(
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

    pub(in crate::m3) fn clear_timed(&mut self) {
        self.timed.clear();
    }

    pub(in crate::m3) fn set_preview(&mut self, markers: Vec<(M3GroundMarkerKind, [i32; 2])>) {
        self.preview = markers;
    }

    pub(in crate::m3) fn clear_preview(&mut self) {
        self.preview.clear();
    }

    pub(in crate::m3) fn prune_expired(&mut self, now_tick: u32) {
        self.timed
            .retain(|m| now_tick.saturating_sub(m.start_tick) <= M3_GROUND_MARKER_LIFETIME_TICKS);
    }

    pub(in crate::m3) fn fill_active_markers(
        &self,
        now_tick: u32,
        out: &mut Vec<M3GroundMarkerDraw>,
    ) {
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

pub(in crate::m3) fn m3_terrain_type_at(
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

pub(in crate::m3) fn m3_marker_kind_for_slot(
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
pub(in crate::m3) struct CachedLightningDef {
    pub(in crate::m3) def: M3LightningDef,
    pub(in crate::m3) body_slot: Option<M3LightningTextureSlot>,
    pub(in crate::m3) branch_slot: Option<M3LightningTextureSlot>,
}

pub(in crate::m3) struct M3LightningSystem {
    pub(in crate::m3) renderer: M3LightningRenderer,
    pub(in crate::m3) defs: HashMap<FourCC, CachedLightningDef>,
    pub(in crate::m3) scratch_draws: Vec<M3LightningBoltDraw>,
    pub(in crate::m3) rng: LocalRng,
}

impl M3LightningSystem {
    pub(in crate::m3) fn new(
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

    pub(in crate::m3) fn update(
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

    pub(in crate::m3) fn clear(&mut self) {
        self.renderer.clear();
    }

    pub(in crate::m3) fn has_vertices(&self) -> bool {
        self.renderer.has_vertices()
    }
}

pub(super) const MONSTER_FLAG_AIRBORNE_MASK: u32 = 0x0c;
pub(super) const DEFAULT_FOOTPRINT_RADIUS_FIXED: i32 = 128;

#[derive(Clone, Copy, Debug)]
pub(super) struct MonsterFootprintProps {
    grounded: bool,
    radius_fixed: i32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct MonsterFootprintTrack {
    last_x: i32,
    last_y: i32,
    accum_dist: i32,
    left_foot: bool,
    last_seen_tick: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::m3) struct FootprintStamp {
    pub(in crate::m3) fixed_x: i32,
    pub(in crate::m3) fixed_y: i32,
    pub(in crate::m3) intensity: u8,
}

pub(in crate::m3) struct M3FootprintTracker {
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
pub(in crate::m3) struct FootprintAdvance {
    pub(in crate::m3) stepped: bool,
    pub(in crate::m3) rewound: bool,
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

    pub(in crate::m3) fn advance(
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
