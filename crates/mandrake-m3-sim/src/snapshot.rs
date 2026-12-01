use std::collections::BTreeMap;
use std::fmt;

use mandrake_common::FourCC;

use crate::M3Sim;
use crate::monsters::MONS_FLAG_INACTIVE;
use crate::physics::{OBJ_FLAG_INACTIVE, OBJ_FLAG_SUBMERGED};
use crate::projectiles::{M3BloodMark, M3GroundStain, M3SpriteContrailEvent};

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

#[derive(Debug, Clone, PartialEq)]
pub struct M3MonsterSnapshot {
    pub monster_index: usize,
    pub monster_id: i16,
    pub object_index: usize,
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
    pub vitality: i16,
    pub max_vitality: i16,
    pub mana_fraction: Option<f32>,
    pub unit_tag: FourCC,
    pub mons_tag: FourCC,
    pub skmd_tag: Option<FourCC>,
    pub skmd_part: u16,
    pub attached_skmd_parts: Vec<u16>,
    pub skan_tag: Option<FourCC>,
    pub anim_index: Option<u16>,
    pub frame_index: i16,
    pub frame_frac: f32,
    pub prev_anim: Option<u16>,
    pub prev_frame: i16,
    pub blend_weight: f32,
    pub scale: i16,
    pub action: u8,
    pub kills: u32,
    pub damage_dealt: u32,
    pub damage_taken: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3ProjectileSnapshot {
    pub object_index: usize,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub vx: i16,
    pub vy: i16,
    pub vz: i16,
    pub facing: u16,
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
    pub team_index: Option<i16>,
    pub unit_tag: Option<FourCC>,
    pub spri_tag: Option<FourCC>,
    pub scale: i16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3ScenerySnapshot {
    pub object_index: usize,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub facing: u16,
    pub scale: i16,
    pub col_radius: i16,
    pub min_z: i16,
    pub max_z: i16,
    pub sway: bool,
    pub skmd_tag: Option<FourCC>,
    pub skmd_part: u16,
    pub attached_skmd_parts: Vec<u16>,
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

#[derive(Debug, Clone, PartialEq)]
pub struct M3SimSnapshot {
    pub tick: u32,
    pub game_over: Option<M3GameOutcome>,
    pub monsters: Vec<M3MonsterSnapshot>,
    pub projectiles: Vec<M3ProjectileSnapshot>,
    pub scenery: Vec<M3ScenerySnapshot>,
    pub explosions: Vec<M3ExplosionSnapshot>,
    pub wind_velocity: [i32; 3],
    pub local_lights: Vec<M3LocalLightSnapshot>,
    pub blood_marks: Vec<M3BloodMark>,
    pub ground_stains: Vec<M3GroundStain>,
    pub sprite_contrails: Vec<M3SpriteContrailEvent>,
    pub subtitle: Option<String>,
    pub fade: Option<M3FadeState>,
    pub camera_hint: Option<M3CameraHint>,
    pub narration_events: Vec<M3NarrationEvent>,
    pub sound_events: Vec<M3SoundEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3UnitCarnageRow {
    pub monster_index: usize,
    pub monster_id: i16,
    pub team_index: i16,
    pub unit_tag: FourCC,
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
                    && active
                    && !is_ambient
                    && (m.flags & crate::monsters::MONS_FLAG_UNCONTROLLABLE) == 0;
                M3MonsterSnapshot {
                    monster_index: mi,
                    monster_id: m.identifier,
                    object_index: m.object_index,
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
                    vitality: obj.vitality,
                    max_vitality: obj.max_vitality,
                    mana_fraction,
                    unit_tag: m.unit_tag,
                    mons_tag: m.monster_tag,
                    skmd_tag,
                    skmd_part: obj.skmd_part,
                    attached_skmd_parts: obj.attached_skmd_parts.to_vec_fast(),
                    skan_tag,
                    anim_index: obj.current_anim,
                    frame_index: obj.current_frame,
                    frame_frac: (obj.anim_accum as f32 / 65536.0).clamp(0.0, 1.0),
                    prev_anim: obj.prev_anim,
                    prev_frame: obj.prev_frame,
                    blend_weight: obj.blend_weight.clamp(0.0, 1.0),
                    scale: obj.scale,
                    action: m.action,
                    kills: m.kills,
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
                x: obj.x,
                y: obj.y,
                z: obj.z,
                vx,
                vy,
                vz,
                facing: obj.facing,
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
                team_index,
                unit_tag,
                spri_tag,
                scale: obj.scale,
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
        projectiles.extend(self.visual_events.dormant_projectiles.iter().map(|d| {
            build_proj_snap(
                d.def_tag,
                d.object_index,
                d.owner_monster,
                d.visual_owner,
                0,
                0,
                0,
            )
        }));

        let scenery = self
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.scenery_tag.is_some() && (o.owner_type == 1 || o.owner_type == 0))
            .map(|(oi, o)| M3ScenerySnapshot {
                object_index: oi,
                x: o.x,
                y: o.y,
                z: o.z,
                facing: o.facing,
                scale: o.scale,
                col_radius: o.col_radius,
                min_z: o.min_z,
                max_z: o.max_z,
                sway: o.sway,
                skmd_tag: o.skmd_tag,
                skmd_part: o.skmd_part,
                attached_skmd_parts: o.attached_skmd_parts.to_vec_fast(),
                alive: (o.flags & OBJ_FLAG_INACTIVE) == 0,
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

        let wind_velocity = self
            .model_animations
            .as_ref()
            .map_or([0, 0, 0], |w| w.current);

        let local_lights = self.cached_local_lights.clone();

        M3SimSnapshot {
            tick: self.tick,
            game_over: self.map_actions.game_outcome,
            monsters,
            projectiles,
            scenery,
            explosions,
            wind_velocity,
            local_lights,
            blood_marks: self.visual_events.blood_marks.clone(),
            ground_stains: self.visual_events.ground_stains.clone(),
            sprite_contrails: self.visual_events.sprite_contrails.clone(),
            subtitle: self.map_actions.active_subtitle.clone(),
            fade: self.map_actions.active_fade,
            camera_hint: self.map_actions.last_camera_hint,
            narration_events: self.map_actions.narration_events.clone(),
            sound_events: self.sound_events.clone(),
        }
    }

    pub fn carnage_report(&self) -> M3CarnageReport {
        let mut by_team: BTreeMap<i16, M3TeamCarnageRow> = BTreeMap::new();
        let mut units = Vec::with_capacity(self.monsters.len());

        for (mi, m) in self.monsters.iter().enumerate() {
            let entry = by_team.entry(m.team).or_insert_with(|| M3TeamCarnageRow {
                team_index: m.team,
                units_total: 0,
                units_alive: 0,
                kills: 0,
                casualties: 0,
                damage_dealt: 0,
                damage_taken: 0,
            });
            entry.units_total += 1;
            if m.alive {
                entry.units_alive += 1;
            }
            units.push(M3UnitCarnageRow {
                monster_index: mi,
                monster_id: m.identifier,
                team_index: m.team,
                unit_tag: m.unit_tag,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpse_snapshot_exposes_death_anim_clamped_final_frame_and_blood_events() {
        let dir = crate::m3_dir();
        let film_path = crate::m3_films_dir().join("01yu_yursgrad");
        if !dir.exists() || !film_path.exists() {
            return;
        }
        let bytes = std::fs::read(&film_path).expect("read 01yu_yursgrad");
        let mut sim = M3Sim::new_recording(&dir, &bytes).expect("init 01yu_yursgrad");

        let mut saw_mid_death = false;
        let mut saw_resting_corpse = false;
        let mut saw_blood_contrail = false;

        for _ in 0..2350 {
            sim.step().expect("step 01yu_yursgrad");
            if sim.tick == 2190 {
                let snap = sim.snapshot();
                if snap.projectiles.iter().any(|p| {
                    p.proj_tag == FourCC(*b"gopp")
                        && p.skan_tag.is_some()
                        && p.anim_index.is_some()
                        && p.frame_index > 0
                        && p.anim_clamped
                        && p.unit_tag.is_some()
                        && p.team_index.is_some()
                }) {
                    saw_mid_death = true;
                }
            }
            if !saw_blood_contrail && !sim.visual_events.sprite_contrails.is_empty() {
                saw_blood_contrail = true;
            }
            if sim.tick == 2300 {
                let snap = sim.snapshot();
                if snap.projectiles.iter().any(|p| {
                    p.proj_tag == FourCC(*b"gopq")
                        && p.skan_tag.is_some()
                        && p.anim_index.is_some()
                        && p.frame_index > 0
                        && p.anim_clamped
                        && p.unit_tag.is_some()
                        && p.team_index.is_some()
                }) {
                    saw_resting_corpse = true;
                }
            }
        }

        let snap = sim.snapshot();
        assert!(
            saw_mid_death,
            "expected falling corpse projectile with death skan anim, frame > 0, and team info"
        );
        assert!(
            saw_resting_corpse,
            "expected resting corpse (gopq) to retain clamped final death frame and team info"
        );
        assert!(
            saw_blood_contrail,
            "expected flying blood projectiles to emit sprite contrail events"
        );
        assert!(
            !snap.blood_marks.is_empty(),
            "expected landed blood droplets to emit persistent blood marks"
        );
    }

    #[test]
    fn scenery_snapshot_exposes_deterministic_skmd_part_on_02ci() {
        let dir = crate::m3_dir();
        let film_path = crate::m3_films_dir().join("02ci_short");
        if !dir.exists() || !film_path.exists() {
            return;
        }
        let bytes = std::fs::read(&film_path).expect("read 02ci_short");
        let sim = M3Sim::new_recording(&dir, &bytes).expect("init 02ci_short");
        let snap = sim.snapshot();

        let trees: Vec<&M3ScenerySnapshot> = snap
            .scenery
            .iter()
            .filter(|s| s.skmd_tag == Some(FourCC(*b"02t1")))
            .collect();
        assert!(!trees.is_empty(), "expected 02t1 tree scenery on 02ci");

        let mut distinct_parts = std::collections::BTreeSet::new();
        for t in &trees {
            assert_eq!(
                t.skmd_part, sim.objects[t.object_index].skmd_part,
                "snapshot skmd_part must mirror sim object skmd_part"
            );
            distinct_parts.insert(t.skmd_part);
        }
        assert!(
            distinct_parts.len() > 1,
            "expected weighted 02t1 trees to span multiple deterministic parts, got {distinct_parts:?}"
        );
        let sway_count = snap.scenery.iter().filter(|s| s.sway).count();
        let flags_summary: Vec<_> = sim
            .data
            .scenery_defs
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string(),
                    format!("{:#x}", v.flags),
                    v.intact_skmd.map(|s| s.to_string()),
                )
            })
            .collect();
        assert!(
            sway_count > 0,
            "expected swaying scenery on 02ci, defs={flags_summary:?}"
        );
    }

    #[test]
    fn monster_snapshot_exposes_berserk_sword_and_axe_attached_parts_on_01yu() {
        let dir = crate::m3_dir();
        let film_path = crate::m3_films_dir().join("01yu_yursgrad");
        if !dir.exists() || !film_path.exists() {
            return;
        }
        let bytes = std::fs::read(&film_path).expect("read 01yu_yursgrad");
        let sim = M3Sim::new_recording(&dir, &bytes).expect("init 01yu_yursgrad");
        let snap = sim.snapshot();

        let berserks: Vec<&M3MonsterSnapshot> = snap
            .monsters
            .iter()
            .filter(|m| m.skmd_tag == Some(FourCC(*b"gobm")))
            .collect();
        assert!(!berserks.is_empty(), "expected gobm Berserks on 01yu");

        let mut film_parts = std::collections::BTreeSet::new();
        for b in &berserks {
            let obj = &sim.objects[b.object_index];
            assert_eq!(b.skmd_part, obj.skmd_part);
            assert_eq!(b.attached_skmd_parts, obj.attached_skmd_parts);
            assert_eq!(
                b.attached_skmd_parts.len(),
                1,
                "gobm attaches besw at origin_sword"
            );
            assert!(
                b.attached_skmd_parts[0] < 3,
                "besw has 3 parts (sword, sword2, axe)"
            );
            film_parts.insert(b.attached_skmd_parts[0]);
        }
        assert!(
            film_parts.len() > 1,
            "expected multiple besw variants on 01yu_yursgrad, got {film_parts:?}"
        );

        let solo = M3Sim::new_solo_from_dir(&dir, FourCC(*b"01yu"), 2, 0x1234_5678)
            .expect("init 01yu solo");
        let solo_snap = solo.snapshot();
        let mut solo_parts = std::collections::BTreeSet::new();
        for b in solo_snap
            .monsters
            .iter()
            .filter(|m| m.skmd_tag == Some(FourCC(*b"gobm")))
        {
            assert_eq!(b.attached_skmd_parts.len(), 1);
            solo_parts.insert(b.attached_skmd_parts[0]);
        }
        assert!(
            solo_parts.contains(&0) || solo_parts.contains(&1),
            "expected sword variant (0 or 1) among 01yu solo Berserks, got {solo_parts:?}"
        );
        assert!(
            solo_parts.contains(&2),
            "expected axe variant (2) among 01yu solo Berserks, got {solo_parts:?}"
        );
    }

    #[test]
    fn dead_corpses_persist_through_tick_8700_and_objects_stay_bounded_on_01yu() {
        let dir = crate::m3_dir();
        let film_path = crate::m3_films_dir().join("01yu_yursgrad");
        if !dir.exists() || !film_path.exists() {
            return;
        }
        let bytes = std::fs::read(&film_path).expect("read 01yu_yursgrad");
        let mut sim = M3Sim::new(&dir, &bytes).expect("init 01yu_yursgrad");

        let mut prev_mysd = 0usize;
        let mut prev_gopq = 0usize;
        let mut total_drained_blood = 0usize;

        for tick in 0..=8700u32 {
            sim.step().expect("step 01yu_yursgrad");
            total_drained_blood += sim.drain_blood_marks().len();
            let _ = sim.drain_ground_stains();

            if matches!(tick, 2600 | 4000 | 6000 | 8000 | 8700) {
                let snap = sim.snapshot();
                assert!(
                    snap.blood_marks.is_empty(),
                    "drained blood_marks must not accumulate in snapshot at tick {tick}"
                );
                assert!(
                    snap.ground_stains.is_empty(),
                    "drained ground_stains must not accumulate in snapshot at tick {tick}"
                );
                let mysd_count = snap
                    .projectiles
                    .iter()
                    .filter(|p| {
                        p.proj_tag == FourCC(*b"mysd")
                            && p.skmd_tag.is_some()
                            && p.anim_clamped
                            && p.frame_index > 0
                            && p.unit_tag.is_some()
                    })
                    .count();
                let gopq_count = snap
                    .projectiles
                    .iter()
                    .filter(|p| p.proj_tag == FourCC(*b"gopq") && p.skmd_tag.is_some())
                    .count();
                assert!(
                    mysd_count >= prev_mysd,
                    "dormant mysd corpses must never disappear (tick {tick}: {mysd_count} < {prev_mysd})"
                );
                assert!(
                    gopq_count >= prev_gopq,
                    "resting gopq corpses must never disappear (tick {tick}: {gopq_count} < {prev_gopq})"
                );
                assert!(
                    sim.objects.len() < 2000,
                    "sim.objects must recycle dead projectile slots (tick {tick}: len={})",
                    sim.objects.len()
                );
                prev_mysd = mysd_count;
                prev_gopq = gopq_count;
            }
        }

        assert!(
            prev_mysd >= 15,
            "expected dormant Myrkridia corpses (mysd) to persist through tick 8700, got {prev_mysd}"
        );
        assert!(
            prev_gopq >= 6,
            "expected resting villager corpses (gopq) to persist through tick 8700, got {prev_gopq}"
        );
        assert!(
            total_drained_blood >= 1000,
            "expected >1000 drained blood marks across 01yu_yursgrad, got {total_drained_blood}"
        );
    }

    #[test]
    fn monster_snapshot_exposes_fractional_skan_frame_and_blend_state() {
        let dir = crate::m3_dir();
        let film_path = crate::m3_films_dir().join("01yu_yursgrad");
        if !dir.exists() || !film_path.exists() {
            return;
        }
        let bytes = std::fs::read(&film_path).expect("read 01yu_yursgrad");
        let mut sim = M3Sim::new_recording(&dir, &bytes).expect("init 01yu_yursgrad");

        let mut saw_frac = false;
        let mut saw_blend = false;
        for _ in 0..180 {
            sim.step().expect("step 01yu_yursgrad");
            let snap = sim.snapshot();
            for m in &snap.monsters {
                assert!(
                    (0.0..=1.0).contains(&m.frame_frac),
                    "frame_frac out of range: {}",
                    m.frame_frac
                );
                assert!(
                    (0.0..=1.0).contains(&m.blend_weight),
                    "blend_weight out of range: {}",
                    m.blend_weight
                );
                if m.frame_frac > 0.01 && m.frame_frac < 0.99 {
                    saw_frac = true;
                }
                if m.prev_anim.is_some() && m.blend_weight > 0.01 && m.blend_weight < 0.99 {
                    saw_blend = true;
                }
            }
            if saw_frac && saw_blend {
                break;
            }
        }
        assert!(
            saw_frac,
            "expected monsters on 01yu_yursgrad to expose fractional skan frame_frac in (0, 1)"
        );
        assert!(
            saw_blend,
            "expected monsters on 01yu_yursgrad to expose prev_anim + blend_weight cross-fade"
        );
    }

    #[test]
    fn monster_snapshot_flags_submerged_enemy_wights_on_08tm() {
        let dir = crate::m3_dir();
        let film_path = crate::m3_films_dir().join("legendary/08 - 1.3.1 Battle Myrgard");
        if !dir.exists() || !film_path.exists() {
            return;
        }
        let bytes = std::fs::read(&film_path).expect("read 08tm_leg");
        let sim = M3Sim::new_recording(&dir, &bytes).expect("init 08tm_leg");
        let snap = sim.snapshot();

        let submerged_enemies: Vec<&M3MonsterSnapshot> = snap
            .monsters
            .iter()
            .filter(|m| m.active && m.team_index != 0 && m.submerged)
            .collect();
        let surfaced_allies: Vec<&M3MonsterSnapshot> = snap
            .monsters
            .iter()
            .filter(|m| m.active && m.team_index == 0 && !m.submerged)
            .collect();
        assert!(
            !submerged_enemies.is_empty(),
            "expected active submerged enemy units (wights) on 08tm_leg at tick 0"
        );
        assert!(
            !surfaced_allies.is_empty(),
            "expected active surfaced player units on 08tm_leg at tick 0"
        );
        for m in &submerged_enemies {
            let obj = &sim.objects[m.object_index];
            assert_ne!(obj.flags & OBJ_FLAG_SUBMERGED, 0);
        }
    }

    #[test]
    fn monster_snapshot_exposes_mana_fraction_for_warlock_and_none_for_non_mana_units() {
        let dir = crate::m3_dir();
        if !dir.join("tags/small.tag").is_file() {
            return;
        }
        let mut found_warlock = false;
        let mut found_non_mana = false;
        for mesh_id in [
            FourCC(*b"02ci"),
            FourCC(*b"03lm"),
            FourCC(*b"04tp"),
            FourCC(*b"05fg"),
            FourCC(*b"08tm"),
            FourCC(*b"09th"),
            FourCC(*b"10im"),
            FourCC(*b"12ls"),
            FourCC(*b"13tr"),
            FourCC(*b"18tu"),
        ] {
            let Ok(sim) = M3Sim::new_solo_from_dir(&dir, mesh_id, 2, 1) else {
                continue;
            };
            let snap = sim.snapshot();
            for m in &snap.monsters {
                if m.mons_tag == FourCC(*b"warl") || m.unit_tag == FourCC(*b"warl") {
                    assert!(
                        m.mana_fraction.is_some(),
                        "warlock on {mesh_id} must expose mana_fraction"
                    );
                    let frac = m.mana_fraction.unwrap();
                    assert!(
                        (0.0..=1.0).contains(&frac) && frac > 0.0,
                        "initial warlock mana_fraction on {mesh_id} should be in (0, 1], got {frac}"
                    );
                    found_warlock = true;
                } else if m.mons_tag == FourCC(*b"bers")
                    || m.mons_tag == FourCC(*b"arch")
                    || m.mons_tag == FourCC(*b"dwar")
                {
                    assert!(
                        m.mana_fraction.is_none(),
                        "non-mana unit {} on {mesh_id} must have mana_fraction == None",
                        m.mons_tag
                    );
                    found_non_mana = true;
                }
            }
            if found_warlock && found_non_mana {
                break;
            }
        }
        assert!(found_warlock, "expected a warl unit in Myth III solo maps");
        assert!(
            found_non_mana,
            "expected a non-mana unit in Myth III solo maps"
        );
    }

    #[test]
    fn scenery_snapshot_reflects_runtime_spawn_delete_and_slot_reuse() {
        let dir = crate::data::m3_dir();
        if !dir.join("tags/small.tag").is_file() {
            return;
        }
        let mut sim = M3Sim::new_solo_from_dir(&dir, FourCC(*b"02ci"), 2, 1).expect("load 02ci");
        let scen_oi = sim
            .objects
            .iter()
            .position(|o| o.owner_type == 1 && o.scenery_tag.is_some())
            .expect("initial scenery object");
        let cloned_scenery = sim.objects[scen_oi].clone();

        crate::setup::delete_object_slot(&mut sim.objects, scen_oi);
        sim.objects[scen_oi].owner_type = 3;
        sim.objects[scen_oi].flags &= !OBJ_FLAG_INACTIVE;
        let snap_after_reuse = sim.snapshot();
        assert!(
            !snap_after_reuse
                .scenery
                .iter()
                .any(|s| s.object_index == scen_oi),
            "deleted and reused scenery slot must not appear in snapshot.scenery"
        );

        let new_oi = sim.objects.len();
        sim.objects.push(cloned_scenery);
        let snap_after_spawn = sim.snapshot();
        assert!(
            snap_after_spawn
                .scenery
                .iter()
                .any(|s| s.object_index == new_oi && s.alive),
            "runtime-spawned scenery must appear in snapshot.scenery"
        );
    }
}
