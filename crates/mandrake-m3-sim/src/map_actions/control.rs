use std::collections::HashMap;

use mandrake_common::FourCC;

use crate::data::M3Data;
use crate::monsters::{MONS_FLAG_CHASING, MONS_FLAG_HAS_TARGET, MONS_FLAG_INACTIVE};
use crate::physics::OBJ_FLAG_INACTIVE;
use crate::projectiles::{DEATH_NORMAL, M3Projectile};
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};

use super::*;

impl MapActionRuntime {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_ctrl_with_combat(
        &mut self,
        idx: usize,
        tick: u32,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &mut Vec<M3Object>,
        monsters: &mut Vec<M3Monster>,
        projectiles: &mut Vec<M3Projectile>,
        mut explosions: Option<&mut Vec<crate::combat::M3Explosion>>,
        mut team_stats: Option<&mut HashMap<i16, crate::combat::TeamCombatStats>>,
        mut mesh_effects: Option<&mut Vec<Option<crate::physics::M3MeshEffect>>>,
        mut fire: Option<&mut crate::fire::FireState>,
        mons_counters: &mut HashMap<FourCC, i16>,
        initializers: &mut [crate::setup::InitializerSlot],
    ) -> u32 {
        let mut subj_ids = Vec::new();
        self.collect_param_values(idx, b"subj", 0, &mut subj_ids);
        subj_ids.truncate(0x190);

        let mut raised_z: HashMap<i32, (i32, i16)> = HashMap::new();
        if let Some(heig_vals) = self.find_first_param_values(idx, b"heig", Some(TYPE_DISTANCE), 0)
        {
            let from = heig_vals[0];
            let range = heig_vals.get(1).copied().filter(|&to| to != from);
            for &raw_id in &subj_ids {
                let id = raw_id as i16;
                let Some(marker) = data
                    .mesh
                    .mesh
                    .markers
                    .iter()
                    .find(|mk| mk.marker_type == 3 && mk.marker_id == id)
                else {
                    continue;
                };
                let amount = match range {
                    Some(to) => from
                        .wrapping_add(i32::from(rng.draw(SITE_CTRL_HEIG)) % to.wrapping_sub(from)),
                    None => from,
                };
                let ground = crate::physics::get_mesh_height(
                    &data.mesh.mesh,
                    marker.x,
                    marker.y,
                    crate::physics::MeshHeightMode::Surface,
                );
                let new_z = marker.z.wrapping_add(amount);
                let height = new_z.wrapping_sub(ground) as i16;
                if height != -1 {
                    raised_z.insert(raw_id, (new_z, height));
                }
            }
        }

        let make_visi = self.param_flag(idx, b"visi") || self.param_flag(idx, b"moso");
        let make_invi = self.param_flag(idx, b"invi");
        let with_fade = self.param_flag(idx, b"fade");
        let vis_mode: i16 = if self.param_flag(idx, b"tain") {
            2
        } else if self.param_flag(idx, b"blam") {
            1
        } else if self.param_flag(idx, b"moen") {
            0
        } else {
            -1
        };
        let invi_mode: i16 = if with_fade { 3 } else { vis_mode };
        let _reinforcements = self.param_flag(idx, b"rein");

        if make_visi {
            for &marker_id in &subj_ids {
                let mut newly_spawned = false;
                let target_mi = if let Some(mi) = monsters
                    .iter()
                    .position(|m| i32::from(m.identifier) == marker_id && m.alive)
                {
                    monsters[mi].flags &= !MONS_FLAG_INACTIVE;
                    let oi = monsters[mi].object_index;
                    objects[oi].flags &= !OBJ_FLAG_INACTIVE;
                    Some(mi)
                } else if !self.spawned_monster_markers.contains(&(marker_id as i16))
                    && monsters
                        .iter()
                        .all(|m| i32::from(m.identifier) != marker_id)
                {
                    let spawned = crate::setup::spawn_monster_by_marker_id_with_inits(
                        data,
                        rng,
                        marker_id as i16,
                        initializers,
                        &mut crate::setup::MonsterSpawnState {
                            objects,
                            monsters,
                            projectiles,
                            mons_counters,
                            datum_ids: &mut self.datum_ids,
                        },
                    );
                    if spawned.is_some() {
                        self.spawned_monster_markers.insert(marker_id as i16);
                        newly_spawned = true;
                    }
                    spawned
                } else {
                    None
                };
                if let Some(mi) = target_mi {
                    let marker = data
                        .mesh
                        .mesh
                        .markers
                        .iter()
                        .find(|mk| mk.marker_type == 3 && i32::from(mk.marker_id) == marker_id);
                    if newly_spawned && let Some(&(new_z, new_hover)) = raised_z.get(&marker_id) {
                        let oi = monsters[mi].object_index;
                        objects[oi].z = new_z;
                        objects[oi].hover_height = new_hover;
                    }
                    let marker_flag_8 = marker.is_some_and(|mk| (mk.flags & 8) != 0);
                    if !marker_flag_8 {
                        if vis_mode == 0 {
                            let oi = monsters[mi].object_index;
                            if let Some(prgr_tag) = data
                                .monster_defs
                                .get(&monsters[mi].monster_tag)
                                .and_then(|d| d.prgr_entrance)
                            {
                                let origin = marker.map_or(
                                    [objects[oi].x, objects[oi].y, objects[oi].z],
                                    |mk| {
                                        let oz = raised_z.get(&marker_id).map_or(mk.z, |&(z, _)| z);
                                        [mk.x, mk.y, oz]
                                    },
                                );
                                let params = crate::projectiles::ProjectileGroupParams {
                                    flags: 0,
                                    origin,
                                    speed: 0,
                                    vel: [0, 0, 0],
                                    owner_monster: Some(mi),
                                    owner_object: Some(oi),
                                    visual_owner: None,
                                };
                                let mut fallback_stats = HashMap::new();
                                let stats =
                                    team_stats.as_deref_mut().unwrap_or(&mut fallback_stats);
                                let mut entrance_visuals =
                                    crate::projectiles::M3ProjectileVisualEvents::default();
                                let mut sctx = crate::ctx::M3SimCtx {
                                    tick,
                                    data,
                                    rng,
                                    objects,
                                    monsters,
                                    projectiles,
                                    explosions: explosions.as_deref_mut(),
                                    team_stats: stats,
                                    visual_events: Some(&mut entrance_visuals),
                                    sound: Some(crate::snapshot::M3SoundSink {
                                        tick,
                                        events: &mut self.sound_events,
                                    }),
                                    mesh_effects: mesh_effects.as_deref_mut(),
                                    datum_ids: Some(&mut self.datum_ids),
                                    fire: fire.as_deref_mut(),
                                    scenery_grid: None,
                                };
                                crate::projectiles::spawn_projectile_group_ctx(
                                    &mut sctx, prgr_tag, oi, params,
                                );
                                for ev in entrance_visuals.lpgr_spawns {
                                    self.lpgr_spawns.push((
                                        ev.x,
                                        ev.y,
                                        ev.z,
                                        ev.facing,
                                        ev.lpgr_tag,
                                        ev.unit_tag,
                                    ));
                                }
                            }
                            objects[oi].flags |=
                                OBJ_FLAG_INACTIVE | crate::physics::OBJ_FLAG_ON_GROUND;
                            monsters[mi].flags |= MONS_FLAG_INACTIVE | 0x0200_0000;
                            let floor_z = crate::physics::get_mesh_height(
                                &data.mesh.mesh,
                                objects[oi].x,
                                objects[oi].y,
                                crate::physics::MeshHeightMode::Physical,
                            );
                            objects[oi].z = floor_z;
                            objects[oi].hover_height = 0;
                        } else if matches!(vis_mode, 1 | 2) {
                            let _ = rng.draw(SITE_CTRL_VISI);
                            let oi = monsters[mi].object_index;
                            let lpgr_tag = if vis_mode == 2 {
                                FourCC(*b"taeg")
                            } else {
                                FourCC(*b"teio")
                            };
                            self.lpgr_spawns.push((
                                objects[oi].x,
                                objects[oi].y,
                                objects[oi].z,
                                objects[oi].facing,
                                lpgr_tag,
                                Some(monsters[mi].unit_tag),
                            ));
                        }
                    }
                }
            }
        }

        if make_invi {
            for &marker_id in &subj_ids {
                if let Some(mi) = monsters
                    .iter()
                    .position(|m| i32::from(m.identifier) == marker_id && m.alive)
                {
                    if matches!(invi_mode, 1..=3) {
                        let _ = rng.draw(SITE_CTRL_INVI);
                    }
                    monsters[mi].flags = (monsters[mi].flags | MONS_FLAG_INACTIVE)
                        & !(MONS_FLAG_HAS_TARGET | MONS_FLAG_CHASING);
                    monsters[mi].target = None;
                    monsters[mi].waypoint_count = 0;
                    let oi = monsters[mi].object_index;
                    objects[oi].flags |= OBJ_FLAG_INACTIVE;
                    if with_fade {
                        objects[oi].fade_counter = 0;
                    }
                    crate::projectiles::retarget_after_kill(data, rng, objects, monsters, mi, true);
                }
            }
        }

        let mut living: Vec<usize> = subj_ids
            .iter()
            .filter_map(|&marker_id| {
                monsters
                    .iter()
                    .position(|m| i32::from(m.identifier) == marker_id && m.alive)
            })
            .collect();

        if let Some(proj_vals) = self.find_first_param_values(idx, b"proj", Some(TYPE_OBJECTS), 0) {
            for (&mi, &proj_id) in living.iter().zip(proj_vals.iter()) {
                if let Some(oi) = objects
                    .iter()
                    .position(|o| o.identifier != 0 && i32::from(o.identifier) == proj_id)
                {
                    crate::monsters::give_monster_object(
                        data,
                        rng,
                        objects,
                        monsters,
                        projectiles,
                        mi,
                        oi,
                    );
                }
            }
        }

        let user = self.param_byte_flag(idx, b"user");
        let dnat = self.param_byte_flag(idx, b"dnat");
        let cnba = self.param_byte_flag(idx, b"cnba");
        let igno = self.param_byte_flag(idx, b"igno");
        for &mi in &living {
            if let Some(on) = user {
                if on {
                    monsters[mi].flags |= MONS_FLAG_USER_CONTROLLED;
                } else {
                    monsters[mi].flags &= !MONS_FLAG_USER_CONTROLLED;
                }
            }
            if let Some(on) = dnat {
                if on {
                    monsters[mi].flags2 |= 0x8;
                } else {
                    monsters[mi].flags2 &= !0x8;
                }
            }
            if let Some(on) = cnba {
                if on {
                    monsters[mi].flags2 |= 0x10;
                } else {
                    monsters[mi].flags2 &= !0x10;
                }
            }
            if let Some(on) = igno {
                if on {
                    monsters[mi].flags |= MONS_FLAG_UNCONTROLLABLE;
                    monsters[mi].controllable = false;
                } else {
                    monsters[mi].flags &= !MONS_FLAG_UNCONTROLLABLE;
                    let is_ambient = data
                        .monster_defs
                        .get(&monsters[mi].monster_tag)
                        .is_some_and(crate::data::MonsterDef::is_ambient);
                    monsters[mi].controllable = monsters[mi].team == 0 && !is_ambient;
                    monsters[mi].flags2 &= !0x2;
                }
            }
        }

        if let Some(hefr_vals) = self.find_first_param_values(idx, b"hefr", Some(TYPE_FIXED), 0) {
            let from = hefr_vals[0] >> 8;
            let range = hefr_vals
                .get(1)
                .map_or(0, |&to| to.wrapping_sub(hefr_vals[0]) >> 8);
            for &mi in &living {
                let share = if range > 0 {
                    ((i32::from(rng.draw(SITE_CTRL_HEFR)).wrapping_mul(range)) >> 16)
                        .wrapping_add(from)
                } else {
                    from
                };
                if share <= 0 {
                    let mut fallback_stats = HashMap::new();
                    let stats = team_stats.as_deref_mut().unwrap_or(&mut fallback_stats);
                    let mut kctx = crate::ctx::M3SimCtx {
                        tick,
                        data,
                        rng,
                        objects,
                        monsters,
                        projectiles,
                        explosions: explosions.as_deref_mut(),
                        team_stats: stats,
                        visual_events: None,
                        sound: None,
                        mesh_effects: mesh_effects.as_deref_mut(),
                        datum_ids: Some(&mut self.datum_ids),
                        fire: None,
                        scenery_grid: None,
                    };
                    crate::projectiles::kill_monster_ctx(&mut kctx, mi, DEATH_NORMAL, None, None);
                } else {
                    let oi = monsters[mi].object_index;
                    let max_hp = i32::from(objects[oi].max_vitality);
                    objects[oi].vitality = ((share.wrapping_mul(max_hp)) >> 8) as i16;
                }
            }
        }

        if let Some(head_val) = self
            .find_first_param_values(idx, b"head", Some(TYPE_FIXED), 0)
            .and_then(|v| v.first().copied())
        {
            let delta = (head_val >> 8) as i16;
            let mut survivors = Vec::with_capacity(living.len());
            for &mi in &living {
                if !monsters[mi].alive {
                    continue;
                }
                let oi = monsters[mi].object_index;
                let new_hp = objects[oi]
                    .vitality
                    .wrapping_add(delta)
                    .min(objects[oi].max_vitality);
                objects[oi].vitality = new_hp;
                if new_hp <= 0 {
                    let mut fallback_stats = HashMap::new();
                    let stats = team_stats.as_deref_mut().unwrap_or(&mut fallback_stats);
                    let mut kctx = crate::ctx::M3SimCtx {
                        tick,
                        data,
                        rng,
                        objects,
                        monsters,
                        projectiles,
                        explosions: explosions.as_deref_mut(),
                        team_stats: stats,
                        visual_events: None,
                        sound: None,
                        mesh_effects: mesh_effects.as_deref_mut(),
                        datum_ids: Some(&mut self.datum_ids),
                        fire: None,
                        scenery_grid: None,
                    };
                    crate::projectiles::kill_monster_ctx(&mut kctx, mi, DEATH_NORMAL, None, None);
                } else {
                    survivors.push(mi);
                }
            }
            living = survivors;
        }

        if let Some(ammo) = self
            .find_first_param_values(idx, b"ammo", Some(TYPE_INTEGER), 0)
            .and_then(|v| v.first().copied())
        {
            for &mi in &living {
                monsters[mi].ammo_remaining = ammo as i8;
            }
        }

        if let Some(xp) = self
            .find_first_param_values(idx, b"expe", Some(TYPE_INTEGER), 0)
            .and_then(|v| v.first().copied())
        {
            for &mi in &living {
                monsters[mi].experience = i16::from(xp as u8);
            }
        }

        if let Some(lesu) = self
            .find_first_param_values(idx, b"lesu", Some(TYPE_INTEGER), 0)
            .and_then(|v| v.first().copied())
        {
            for &mi in &living {
                monsters[mi].levels_survived = lesu as u8;
            }
        }

        if let Some(on) = self.param_byte_flag(idx, b"majk") {
            for &mi in &living {
                if on {
                    monsters[mi].flags2 |= 0x4;
                } else {
                    monsters[mi].flags2 &= !0x4;
                }
            }
        }

        if self.param_flag(idx, b"remo") {
            for &mi in &living {
                if let Some(coi) = monsters[mi].carried_object.take() {
                    self.datum_ids.delete_object_slot_fast(objects, coi);
                }
                monsters[mi].carried_artifact = None;
                monsters[mi].pickup_object = None;
                monsters[mi].flags |= 0x0800_0000;
            }
        }

        if self.param_flag(idx, b"dele") {
            for &mi in &living {
                if !monsters[mi].alive {
                    continue;
                }
                monsters[mi].alive = false;
                monsters[mi].flags |= MONS_FLAG_INACTIVE;
                monsters[mi].target = None;
                monsters[mi].waypoint_count = 0;
                let oi = monsters[mi].object_index;
                if let Some(coi) = monsters[mi].carried_object.take() {
                    self.datum_ids.delete_object_slot_fast(objects, coi);
                }
                monsters[mi].carried_artifact = None;
                self.datum_ids.delete_object_slot_fast(objects, oi);
                crate::projectiles::retarget_after_kill(data, rng, objects, monsters, mi, true);
                let dead_visual = (monsters[mi].team, monsters[mi].unit_tag);
                for p in projectiles.iter_mut() {
                    let owned_by_dead = p.owner_monster == Some(mi)
                        || objects
                            .get(p.object_index)
                            .is_some_and(|o| o.owner_object == Some(oi));
                    if owned_by_dead {
                        p.visual_owner.get_or_insert(dead_visual);
                    }
                    if p.owner_monster == Some(mi) {
                        p.owner_monster = None;
                    }
                    if p.target_monster == Some(mi) {
                        p.target_monster = None;
                    }
                }
                monsters[mi].identifier = 0;
            }
        }
        3
    }
}
