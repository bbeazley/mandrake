use std::collections::{BTreeMap, HashSet};
use std::fmt;

use mandrake_common::FourCC;

use crate::M3Sim;
use crate::monsters::MONS_FLAG_INACTIVE;
use crate::physics::{OBJ_FLAG_FLOATS, OBJ_FLAG_INACTIVE, OBJ_FLAG_SUBMERGED, distance_3d};
use crate::projectiles::{
    M3BloodMark, M3GroundStain, M3LightningState, M3LpgrSpawnEvent, M3SpriteContrailEvent,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum M3GameOutcomeKind {
    Victory,
    Defeat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3GameOutcome {
    pub kind: M3GameOutcomeKind,
    pub end_tick: u32,
    pub failed_objective: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3SoundEvent {
    pub tick: u32,
    pub sound_tag: FourCC,
    pub position: Option<[i32; 3]>,
}

pub struct M3SoundSink<'a> {
    pub tick: u32,
    pub events: &'a mut Vec<M3SoundEvent>,
}

impl M3SoundSink<'_> {
    pub fn emit(&mut self, sound_tag: FourCC, position: Option<[i32; 3]>) {
        self.events.push(M3SoundEvent {
            tick: self.tick,
            sound_tag,
            position,
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3NarrationEvent {
    pub tick: u32,
    pub sound_tag: FourCC,
    pub subtitle: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct M3FadeState {
    pub color: [f32; 3],
    pub alpha: f32,
    pub fade_in_ticks: i32,
    pub fade_out_ticks: i32,
    pub start_tick: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3CameraHint {
    pub tick: u32,
    pub dest: [i32; 2],
    pub facing: u16,
    pub zoom: Option<i32>,
    pub duration_fixed: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum M3CameraTarget {
    Point {
        dest: Option<[i32; 2]>,
        facing: Option<u16>,
        zoom: Option<i32>,
    },
    RestoreSaved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3CameraMove {
    pub target: M3CameraTarget,
    pub save_current: bool,
    pub linear_speed: Option<i32>,
    pub angular_speed: Option<i32>,
    pub zoom_speed: Option<i32>,
    pub max_time_fixed: Option<i32>,
    pub move_time_fixed: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3CameraShake {
    pub intensity: i32,
    pub duration_ticks: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3CameraAction {
    pub seq: u32,
    pub tick: u32,
    pub control_flags: u16,
    pub keep_control: Option<bool>,
    pub movement: Option<M3CameraMove>,
    pub shake: Option<M3CameraShake>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3AttachedSkmdSnapshot {
    pub bone_slot: u16,
    pub skmd_tag: FourCC,
    pub skmd_part: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3MeshEffectSnapshot {
    pub def_tag: FourCC,
    pub center_cell_x: i16,
    pub center_cell_y: i16,
    pub time: i32,
    pub flags: u32,
    pub amplitude: i16,
    pub radius: i16,
    pub wavelength: i16,
    pub speed: i16,
    pub initial_distance: i16,
    pub camera_shake: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3MeshCellHeight {
    pub cell_index: usize,
    pub physical_height: i16,
    pub render_height: i32,
    pub media_height: i16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3MonsterSnapshot {
    pub monster_index: usize,
    pub monster_id: i16,
    pub object_index: usize,
    pub skelmodel_id: u64,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub facing: u16,
    pub team_index: i16,
    pub controllable: bool,
    pub is_ambient: bool,
    pub alive: bool,
    pub active: bool,
    pub submerged: bool,
    pub floats: bool,
    pub vitality: i16,
    pub max_vitality: i16,
    pub mana_fraction: Option<f32>,
    pub unit_tag: FourCC,
    pub mons_tag: FourCC,
    pub skmd_tag: Option<FourCC>,
    pub skmd_part: u16,
    pub attached_skmd_parts: Vec<u16>,
    pub attached_skmds: Vec<M3AttachedSkmdSnapshot>,
    pub skan_tag: Option<FourCC>,
    pub anim_index: Option<u16>,
    pub frame_index: i16,
    pub frame_frac: f32,
    pub prev_anim: Option<u16>,
    pub prev_frame: i16,
    pub blend_weight: f32,
    pub scale: i16,
    pub action: u8,
    pub ammo_remaining: i8,
    pub kills: u32,
    pub experience: i16,
    pub levels_survived: u8,
    pub damage_dealt: u32,
    pub damage_taken: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3ProjectileSnapshot {
    pub object_index: usize,
    pub object_generation: u32,
    pub skelmodel_id: u64,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub vx: i16,
    pub vy: i16,
    pub vz: i16,
    pub facing: u16,
    pub pitch: i16,
    pub roll: i16,
    pub proj_tag: FourCC,
    pub skmd_tag: Option<FourCC>,
    pub skan_tag: Option<FourCC>,
    pub anim_index: Option<u16>,
    pub frame_index: i16,
    pub frame_frac: f32,
    pub prev_anim: Option<u16>,
    pub prev_frame: i16,
    pub blend_weight: f32,
    pub anim_clamped: bool,
    pub skmd_part: u16,
    pub attached_skmd_parts: Vec<u16>,
    pub attached_skmds: Vec<M3AttachedSkmdSnapshot>,
    pub team_index: Option<i16>,
    pub unit_tag: Option<FourCC>,
    pub spri_tag: Option<FourCC>,
    pub scale: i16,
    pub fade_counter: i8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3ScenerySnapshot {
    pub object_index: usize,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub facing: u16,
    pub pitch: i16,
    pub roll: i16,
    pub scale: i16,
    pub col_radius: i16,
    pub min_z: i16,
    pub max_z: i16,
    pub sway: bool,
    pub animating: bool,
    pub skmd_tag: Option<FourCC>,
    pub skmd_part: u16,
    pub attached_skmd_parts: Vec<u16>,
    pub attached_skmds: Vec<M3AttachedSkmdSnapshot>,
    pub anim_index: Option<u16>,
    pub frame_index: i16,
    pub frame_frac: f32,
    pub prev_anim: Option<u16>,
    pub prev_frame: i16,
    pub blend_weight: f32,
    pub anim_clamped: bool,
    pub alive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3ExplosionSnapshot {
    pub slot_index: usize,
    pub alive: bool,
    pub origin: [i32; 3],
    pub current_radius: i16,
    pub max_radius: i32,
    pub rate_of_expansion: i16,
    pub damage_min: i16,
    pub damage_delta: i16,
    pub velocity_scale: i16,
    pub flags: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3LocalLightSnapshot {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub tag: FourCC,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3LightningSnapshot {
    pub ligh_tag: FourCC,
    pub origin: [i32; 3],
    pub dest: [i32; 3],
    pub cp1: [i32; 3],
    pub cp2: [i32; 3],
    pub age: i32,
    pub state_ticks: i32,
    pub travel_ticks: i32,
    pub state: i16,
    pub segments: i16,
}

impl M3LightningSnapshot {
    fn from_state(bolt: &M3LightningState) -> Self {
        let dist = distance_3d(bolt.origin, bolt.dest);
        Self {
            ligh_tag: bolt.ligh_tag,
            origin: bolt.origin,
            dest: bolt.dest,
            cp1: bolt.cp1,
            cp2: bolt.cp2,
            age: bolt.age,
            state_ticks: bolt.state_ticks,
            travel_ticks: bolt.travel_ticks,
            state: bolt.state,
            segments: (dist / 128) as i16,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3SimSnapshot {
    pub tick: u32,
    pub game_over: Option<M3GameOutcome>,
    pub monsters: Vec<M3MonsterSnapshot>,
    pub minimap_hidden_mons_tags: Vec<FourCC>,
    pub projectiles: Vec<M3ProjectileSnapshot>,
    pub scenery: Vec<M3ScenerySnapshot>,
    pub explosions: Vec<M3ExplosionSnapshot>,
    pub lightning: Vec<M3LightningSnapshot>,
    pub mesh_effects: Vec<M3MeshEffectSnapshot>,
    pub mesh_height_epoch: u64,
    pub mesh_cell_heights: Vec<M3MeshCellHeight>,
    pub tain_pos: Option<[i32; 3]>,
    pub wind_velocity: [i32; 3],
    pub particle_clock_density: Option<u16>,
    pub particle_density_mult: i16,
    pub local_lights: Vec<M3LocalLightSnapshot>,
    pub blood_marks: Vec<M3BloodMark>,
    pub ground_stains: Vec<M3GroundStain>,
    pub sprite_contrails: Vec<M3SpriteContrailEvent>,
    pub lpgr_spawns: Vec<M3LpgrSpawnEvent>,
    pub subtitle: Option<String>,
    pub fade: Option<M3FadeState>,
    pub camera_hint: Option<M3CameraHint>,
    pub camera_actions: Vec<M3CameraAction>,
    pub narration_events: Vec<M3NarrationEvent>,
    pub sound_events: Vec<M3SoundEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3UnitCarnageRow {
    pub monster_index: usize,
    pub monster_id: i16,
    pub team_index: i16,
    pub unit_tag: FourCC,
    pub monster_tag: FourCC,
    pub monster_class: u16,
    pub hidden_in_report: bool,
    pub player_owned: bool,
    pub alive: bool,
    pub kills: u32,
    pub damage_dealt: u32,
    pub damage_taken: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3TeamCarnageRow {
    pub team_index: i16,
    pub units_total: u32,
    pub units_alive: u32,
    pub kills: u32,
    pub casualties: u32,
    pub damage_dealt: u32,
    pub damage_taken: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3CarnageReport {
    pub mesh_id: FourCC,
    pub tick: u32,
    pub outcome: Option<M3GameOutcome>,
    pub teams: Vec<M3TeamCarnageRow>,
    pub units: Vec<M3UnitCarnageRow>,
}

impl fmt::Display for M3CarnageReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let outcome_str = match self.outcome {
            Some(o) if o.kind == M3GameOutcomeKind::Victory => "VICTORY",
            Some(_) => "DEFEAT",
            None => "IN PROGRESS",
        };
        writeln!(
            f,
            "=== Myth III Carnage Report ({}, tick {}, {}) ===",
            self.mesh_id, self.tick, outcome_str
        )?;
        writeln!(
            f,
            "{:<6} {:>7} {:>7} {:>7} {:>10} {:>10} {:>10}",
            "Team", "Total", "Alive", "Kills", "Casualties", "DmgDealt", "DmgTaken"
        )?;
        for t in &self.teams {
            writeln!(
                f,
                "{:<6} {:>7} {:>7} {:>7} {:>10} {:>10} {:>10}",
                t.team_index,
                t.units_total,
                t.units_alive,
                t.kills,
                t.casualties,
                t.damage_dealt,
                t.damage_taken
            )?;
        }
        Ok(())
    }
}

impl M3Sim {
    pub fn snapshot(&self) -> M3SimSnapshot {
        let monsters = self
            .monsters
            .iter()
            .enumerate()
            .map(|(mi, m)| {
                let obj = &self.objects[m.object_index];
                let skmd_tag = obj.skmd_tag;
                let skan_tag = skmd_tag
                    .and_then(|id| self.data.skmd_defs.get(&id))
                    .and_then(|s| s.skan_tag);
                let active = m.alive && (m.flags & MONS_FLAG_INACTIVE) == 0;
                let mons_def = self.data.monster_defs.get(&m.monster_tag);
                let is_ambient = mons_def.is_some_and(|d| d.is_ambient() || d.monster_class() == 6);
                let mana_fraction = mons_def.and_then(|d| {
                    let max_mana = d.i16_at(0x214);
                    if max_mana > 0 {
                        Some((f32::from(m.mana) / f32::from(max_mana)).clamp(0.0, 1.0))
                    } else {
                        None
                    }
                });
                let controllable = m.controllable
                    && m.team == 0
                    && active
                    && !is_ambient
                    && (m.flags & crate::monsters::MONS_FLAG_UNCONTROLLABLE) == 0;
                let (anim_index, frame_index, frame_frac, prev_anim, prev_frame, blend_weight) =
                    if let Some(anim) = obj.current_anim {
                        (
                            Some(anim),
                            obj.current_frame,
                            (obj.anim_accum as f32 / 65536.0).clamp(0.0, 1.0),
                            obj.prev_anim,
                            obj.prev_frame,
                            obj.blend_weight.clamp(0.0, 1.0),
                        )
                    } else if let Some(prev) = obj.prev_anim {
                        (Some(prev), obj.prev_frame, 0.0, None, 0, 0.0)
                    } else {
                        (None, 0, 0.0, None, 0, 0.0)
                    };
                M3MonsterSnapshot {
                    monster_index: mi,
                    monster_id: m.identifier,
                    object_index: m.object_index,
                    skelmodel_id: obj.skelmodel_id,
                    x: obj.x,
                    y: obj.y,
                    z: obj.z,
                    facing: obj.facing,
                    team_index: m.team,
                    controllable,
                    is_ambient,
                    alive: m.alive,
                    active,
                    submerged: (obj.flags & OBJ_FLAG_SUBMERGED) != 0,
                    floats: (obj.flags & OBJ_FLAG_FLOATS) != 0,
                    vitality: obj.vitality,
                    max_vitality: obj.max_vitality,
                    mana_fraction,
                    unit_tag: m.unit_tag,
                    mons_tag: m.monster_tag,
                    skmd_tag,
                    skmd_part: obj.skmd_part,
                    attached_skmd_parts: obj.attached_skmd_parts.to_vec_fast(),
                    attached_skmds: obj
                        .attached_skmds
                        .iter()
                        .map(|a| M3AttachedSkmdSnapshot {
                            bone_slot: a.bone_slot,
                            skmd_tag: a.skmd_tag,
                            skmd_part: a.skmd_part,
                        })
                        .collect(),
                    skan_tag,
                    anim_index,
                    frame_index,
                    frame_frac,
                    prev_anim,
                    prev_frame,
                    blend_weight,
                    scale: obj.scale,
                    action: m.action,
                    ammo_remaining: m.ammo_remaining,
                    kills: m.kills,
                    experience: m.experience,
                    levels_survived: m.levels_survived,
                    damage_dealt: m.damage_dealt,
                    damage_taken: m.damage_taken,
                }
            })
            .collect();

        let build_proj_snap = |def_tag: FourCC,
                               object_index: usize,
                               owner_monster: Option<usize>,
                               visual_owner: Option<(i16, FourCC)>,
                               vx: i16,
                               vy: i16,
                               vz: i16| {
            let obj = &self.objects[object_index];
            let skan_tag = obj
                .skmd_tag
                .and_then(|id| self.data.skmd_defs.get(&id))
                .and_then(|s| s.skan_tag);
            let (
                anim_index,
                frame_index,
                frame_frac,
                prev_anim,
                prev_frame,
                blend_weight,
                anim_clamped,
            ) = if let Some(anim) = obj.current_anim {
                (
                    Some(anim),
                    obj.current_frame,
                    (obj.anim_accum as f32 / 65536.0).clamp(0.0, 1.0),
                    obj.prev_anim,
                    obj.prev_frame,
                    obj.blend_weight.clamp(0.0, 1.0),
                    obj.current_state < 0,
                )
            } else if let Some(prev) = obj.prev_anim {
                (Some(prev), obj.prev_frame, 0.0, None, 0, 0.0, true)
            } else {
                (None, 0, 0.0, None, 0, 0.0, false)
            };
            let (team_index, unit_tag) = if let Some((t, u)) = visual_owner {
                (Some(t), Some(u))
            } else {
                owner_monster
                    .or_else(|| {
                        obj.owner_object
                            .and_then(|oo| self.objects.get(oo))
                            .filter(|owner| owner.owner_type == 2)
                            .and_then(|owner| owner.owner_index)
                    })
                    .and_then(|mi| self.monsters.get(mi))
                    .map_or((None, None), |m| (Some(m.team), Some(m.unit_tag)))
            };
            let spri_tag = self.data.proj_defs.get(&def_tag).and_then(|def| {
                if (def.tag.flags & crate::data::PROJ_FLAG_SPRITE_CONTRAIL) != 0 {
                    def.tag.contrail_or_sprite_tag
                } else {
                    None
                }
            });
            M3ProjectileSnapshot {
                object_index,
                object_generation: obj.generation,
                skelmodel_id: obj.skelmodel_id,
                x: obj.x,
                y: obj.y,
                z: obj.z,
                vx,
                vy,
                vz,
                facing: obj.facing,
                pitch: obj.pitch,
                roll: obj.roll,
                proj_tag: def_tag,
                skmd_tag: obj.skmd_tag,
                skan_tag,
                anim_index,
                frame_index,
                frame_frac,
                prev_anim,
                prev_frame,
                blend_weight,
                anim_clamped,
                skmd_part: obj.skmd_part,
                attached_skmd_parts: obj.attached_skmd_parts.to_vec_fast(),
                attached_skmds: obj
                    .attached_skmds
                    .iter()
                    .map(|a| M3AttachedSkmdSnapshot {
                        bone_slot: a.bone_slot,
                        skmd_tag: a.skmd_tag,
                        skmd_part: a.skmd_part,
                    })
                    .collect(),
                team_index,
                unit_tag,
                spri_tag,
                scale: obj.scale,
                fade_counter: obj.fade_counter,
            }
        };

        let mut projectiles: Vec<M3ProjectileSnapshot> = self
            .projectiles
            .iter()
            .filter(|p| p.alive)
            .map(|p| {
                build_proj_snap(
                    p.def_tag,
                    p.object_index,
                    p.owner_monster,
                    p.visual_owner,
                    p.vx,
                    p.vy,
                    p.vz,
                )
            })
            .collect();
        projectiles.extend(
            self.visual_events
                .dormant_projectiles
                .iter()
                .filter(|d| {
                    self.objects
                        .get(d.object_index)
                        .is_some_and(|o| o.owner_type == 4 && o.dormant_proj_tag == Some(d.def_tag))
                })
                .map(|d| {
                    build_proj_snap(
                        d.def_tag,
                        d.object_index,
                        d.owner_monster,
                        d.visual_owner,
                        0,
                        0,
                        0,
                    )
                }),
        );

        let scenery = self
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.scenery_tag.is_some() && (o.owner_type == 1 || o.owner_type == 0))
            .map(|(oi, o)| {
                let (
                    anim_index,
                    frame_index,
                    frame_frac,
                    prev_anim,
                    prev_frame,
                    blend_weight,
                    anim_clamped,
                ) = if let Some(anim) = o.current_anim {
                    (
                        Some(anim),
                        o.current_frame,
                        (o.anim_accum as f32 / 65536.0).clamp(0.0, 1.0),
                        o.prev_anim,
                        o.prev_frame,
                        o.blend_weight.clamp(0.0, 1.0),
                        o.current_state < 0,
                    )
                } else if let Some(prev) = o.prev_anim {
                    (Some(prev), o.prev_frame, 0.0, None, 0, 0.0, true)
                } else {
                    (None, 0, 0.0, None, 0, 0.0, false)
                };
                M3ScenerySnapshot {
                    object_index: oi,
                    x: o.x,
                    y: o.y,
                    z: o.z,
                    facing: o.facing,
                    pitch: o.pitch,
                    roll: o.roll,
                    scale: o.scale,
                    col_radius: o.col_radius,
                    min_z: o.min_z,
                    max_z: o.max_z,
                    sway: o.sway,
                    animating: o.animating_scenery,
                    skmd_tag: o.skmd_tag,
                    skmd_part: o.skmd_part,
                    attached_skmd_parts: o.attached_skmd_parts.to_vec_fast(),
                    attached_skmds: o
                        .attached_skmds
                        .iter()
                        .map(|a| M3AttachedSkmdSnapshot {
                            bone_slot: a.bone_slot,
                            skmd_tag: a.skmd_tag,
                            skmd_part: a.skmd_part,
                        })
                        .collect(),
                    anim_index,
                    frame_index,
                    frame_frac,
                    prev_anim,
                    prev_frame,
                    blend_weight,
                    anim_clamped,
                    alive: (o.flags & OBJ_FLAG_INACTIVE) == 0,
                }
            })
            .collect();

        let explosions = self
            .explosions
            .iter()
            .enumerate()
            .map(|(slot_index, e)| M3ExplosionSnapshot {
                slot_index,
                alive: e.alive,
                origin: e.origin,
                current_radius: e.current_radius,
                max_radius: e.max_radius,
                rate_of_expansion: e.dmg.rate_of_expansion,
                damage_min: e.dmg.damage_min,
                damage_delta: e.dmg.damage_delta,
                velocity_scale: e.dmg.velocity_scale,
                flags: e.dmg.flags,
            })
            .collect();

        let mut lightning = Vec::new();
        for proj in &self.projectiles {
            for bolt in &proj.orphaned_lightning {
                lightning.push(M3LightningSnapshot::from_state(bolt));
            }
            if let Some(bolt) = proj.lightning.as_ref() {
                lightning.push(M3LightningSnapshot::from_state(bolt));
            }
        }

        let mesh_effects: Vec<M3MeshEffectSnapshot> = self
            .mesh_effects
            .iter()
            .flatten()
            .filter_map(|e| {
                let def = self.data.meef_defs.get(&e.def_tag)?;
                Some(M3MeshEffectSnapshot {
                    def_tag: e.def_tag,
                    center_cell_x: e.center_cell_x,
                    center_cell_y: e.center_cell_y,
                    time: e.time,
                    flags: def.flags,
                    amplitude: def.amplitude,
                    radius: def.radius,
                    wavelength: def.wavelength,
                    speed: def.speed,
                    initial_distance: def.initial_distance,
                    camera_shake: def.camera_shake,
                })
            })
            .collect();

        let mesh_height_epoch = self.visual_events.mesh_height_epoch;
        let mesh_cell_heights: Vec<M3MeshCellHeight> = self
            .visual_events
            .touched_mesh_cells
            .iter()
            .filter_map(|&cell_index| {
                let cell = self.data.mesh.mesh.cells.get(cell_index)?;
                Some(M3MeshCellHeight {
                    cell_index,
                    physical_height: cell.physical_height,
                    render_height: i32::from(cell.physical_height)
                        + i32::from(cell.model_index)
                        + 1,
                    media_height: cell.media_height,
                })
            })
            .collect();

        let tain_pos = self.visual_events.tain_holder.and_then(|mi| {
            let m = self.monsters.get(mi)?;
            let obj = self.objects.get(m.object_index)?;
            let angle = f64::from(obj.facing) * std::f64::consts::TAU / 65536.0;
            let r = f64::from(obj.col_radius);
            let x = obj.x.wrapping_add((angle.cos() * r).round() as i32);
            let y = obj.y.wrapping_add((angle.sin() * r).round() as i32);
            let z = obj
                .z
                .wrapping_add(i32::from(obj.min_z))
                .wrapping_add((i32::from(obj.max_z) - i32::from(obj.min_z)) / 2);
            Some([x, y, z])
        });

        let wind_velocity = self
            .model_animations
            .as_ref()
            .map_or([0, 0, 0], |w| w.current);

        let local_lights = self.cached_local_lights.clone();

        let mut minimap_hidden_mons_tags: Vec<FourCC> = self
            .data
            .monster_defs
            .iter()
            .filter_map(|(&tag, def)| def.is_invisible_on_overhead_map().then_some(tag))
            .collect();
        minimap_hidden_mons_tags.sort_unstable();

        M3SimSnapshot {
            tick: self.tick,
            game_over: self.map_actions.game_outcome,
            monsters,
            minimap_hidden_mons_tags,
            projectiles,
            scenery,
            explosions,
            lightning,
            mesh_effects,
            mesh_height_epoch,
            mesh_cell_heights,
            tain_pos,
            wind_velocity,
            particle_clock_density: self
                .particle_clock
                .as_ref()
                .map(crate::setup::ParticleClockState::current_density),
            particle_density_mult: self.map_actions.particle_density_mult,
            local_lights,
            blood_marks: self.visual_events.blood_marks.clone(),
            ground_stains: self.visual_events.ground_stains.clone(),
            sprite_contrails: self.visual_events.sprite_contrails.clone(),
            lpgr_spawns: self.visual_events.lpgr_spawns.clone(),
            subtitle: self.map_actions.active_subtitle.clone(),
            fade: self.map_actions.active_fade,
            camera_hint: self.map_actions.last_camera_hint,
            camera_actions: self.map_actions.camera_actions.clone(),
            narration_events: self.map_actions.narration_events.clone(),
            sound_events: self.sound_events.clone(),
        }
    }

    fn is_solo_game(&self) -> bool {
        self.data.film.header.game_type == 13
            || (self.data.film.header.mode == 0 && self.data.film.header.players.is_empty())
    }

    fn flag_10_unit_tags(&self) -> HashSet<FourCC> {
        self.data
            .mesh
            .mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == 3 && (p.flags & 0x10) != 0)
            .map(|p| p.tag_id)
            .collect()
    }

    fn monster_player_owned(
        &self,
        m: &crate::setup::M3Monster,
        is_solo: bool,
        flag_10_units: &HashSet<FourCC>,
    ) -> bool {
        if m.team < 0 {
            return false;
        }
        if (m.flags2 & 0x1000) != 0 {
            return true;
        }
        if is_solo {
            let palette_uncontrollable = (m.flags2 & 0x2) != 0
                || self
                    .data
                    .mesh
                    .mesh
                    .palettes
                    .iter()
                    .filter(|p| {
                        p.marker_type == 3
                            && (p.flags & 0x10) == 0
                            && p.team_index() == m.team
                            && p.tag_id == m.unit_tag
                    })
                    .fold((false, true), |(_, all_unco), p| {
                        (true, all_unco && (p.flags & 0x1) != 0)
                    })
                    == (true, true);
            if palette_uncontrollable && !flag_10_units.contains(&m.unit_tag) {
                return false;
            }
        }
        true
    }

    pub fn carnage_report(&self) -> M3CarnageReport {
        let mut by_team: BTreeMap<i16, M3TeamCarnageRow> = BTreeMap::new();
        let mut units = Vec::with_capacity(self.monsters.len());
        let is_solo = self.is_solo_game();
        let flag_10_units = self.flag_10_unit_tags();

        for (mi, m) in self.monsters.iter().enumerate() {
            if m.identifier == 0 {
                continue;
            }
            let mons_def = self.data.monster_defs.get(&m.monster_tag);
            let monster_class = mons_def.map_or(0, crate::data::MonsterDef::monster_class);
            let hidden_in_report = mons_def.is_some_and(|d| {
                (d.flags & crate::data::MONS_DEF_FLAG_CANNOT_BE_AUTOTARGETED) != 0
            });
            let player_owned = self.monster_player_owned(m, is_solo, &flag_10_units);
            let counted_as_survivor_pool = player_owned && !matches!(monster_class, 5 | 6);

            let entry = by_team.entry(m.team).or_insert_with(|| M3TeamCarnageRow {
                team_index: m.team,
                units_total: 0,
                units_alive: 0,
                kills: 0,
                casualties: 0,
                damage_dealt: 0,
                damage_taken: 0,
            });
            if counted_as_survivor_pool {
                entry.units_total += 1;
                if m.alive {
                    entry.units_alive += 1;
                }
            }
            units.push(M3UnitCarnageRow {
                monster_index: mi,
                monster_id: m.identifier,
                team_index: m.team,
                unit_tag: m.unit_tag,
                monster_tag: m.monster_tag,
                monster_class,
                hidden_in_report,
                player_owned,
                alive: m.alive,
                kills: m.kills,
                damage_dealt: m.damage_dealt,
                damage_taken: m.damage_taken,
            });
        }

        for (&team, st) in &self.team_stats {
            let entry = by_team.entry(team).or_insert_with(|| M3TeamCarnageRow {
                team_index: team,
                units_total: 0,
                units_alive: 0,
                kills: 0,
                casualties: 0,
                damage_dealt: 0,
                damage_taken: 0,
            });
            entry.kills = st.kills;
            entry.casualties = st.casualties;
            entry.damage_dealt = st.damage_dealt;
            entry.damage_taken = st.damage_taken;
        }

        M3CarnageReport {
            mesh_id: self.data.film.header.mesh_tag_id,
            tick: self.tick,
            outcome: self.map_actions.game_outcome,
            teams: by_team.into_values().collect(),
            units,
        }
    }

    pub fn non_ambient_survivors(&self, team: i16) -> u32 {
        let is_solo = self.is_solo_game();
        let flag_10_units = self.flag_10_unit_tags();
        self.monsters
            .iter()
            .filter(|m| {
                m.identifier != 0
                    && m.alive
                    && m.team == team
                    && self.monster_player_owned(m, is_solo, &flag_10_units)
                    && !self
                        .data
                        .monster_defs
                        .get(&m.monster_tag)
                        .is_some_and(|d| matches!(d.monster_class(), 5 | 6))
            })
            .count() as u32
    }
}
