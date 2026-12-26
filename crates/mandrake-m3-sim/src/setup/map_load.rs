use super::spawning::{
    effective_palette_team, find_palette, should_place_scenery, take_initializer,
};
use super::*;

pub fn set_up_map(data: &mut M3Data, rng: &mut M3Rng) -> SetupResult {
    let is_network = data.film.header.mode == 1;
    let mut mp_state = if is_network {
        crate::scoring::M3MultiplayerState::new_for_map(data, rng)
    } else {
        crate::scoring::M3MultiplayerState::disabled()
    };

    let particle_clock = data
        .particle_clock_def
        .map(|def| ParticleClockState::init(def, rng));

    let difficulty = data.film.header.difficulty;
    let cooperative =
        (data.film.header.game_options_flags & mandrake_common::game_options::COOPERATIVE) != 0;
    let game_type = data.film.header.game_type;
    let mut objects = Vec::new();
    let mut monsters = Vec::new();
    let mut projectiles = Vec::new();
    let mut mons_counters: HashMap<FourCC, i16> = HashMap::new();
    let mut datum_ids = DatumIds::default();
    let mut initializers: Vec<InitializerSlot> = data
        .film
        .header
        .monster_initializers
        .iter()
        .cloned()
        .map(|init| InitializerSlot { init, used: false })
        .collect();

    let mut impassable_scenery: Vec<(i32, i32, i32)> = Vec::new();
    let mut next_zero_scenery_id: i16 = 1000;
    for (marker_idx, marker) in data.mesh.mesh.markers.iter().enumerate() {
        if marker.marker_type != MARKER_TYPE_SCENERY {
            continue;
        }
        let raw_id = if marker.marker_id == 0 {
            let id = next_zero_scenery_id;
            next_zero_scenery_id = next_zero_scenery_id.wrapping_add(1);
            id
        } else {
            marker.marker_id
        };
        let shifted_id = raw_id.wrapping_add(0x20f5);
        if !should_place_scenery(marker, difficulty) {
            continue;
        }
        let Some(pal) = find_palette(
            &data.mesh.mesh.palettes,
            MARKER_TYPE_SCENERY,
            marker.palette_index,
        ) else {
            continue;
        };
        if is_network {
            let game_type_bit = u32::try_from(game_type)
                .ok()
                .and_then(|g| 1u32.checked_shl(g))
                .unwrap_or(0);
            if (pal.game_type_mask() & game_type_bit) == 0 {
                continue;
            }
        }
        if let Some((obj, impassable)) = spawn_scenery_object(
            data,
            rng,
            pal.tag_id,
            SceneryPlacement {
                x: marker.x,
                y: marker.y,
                z: marker.z,
                yaw: marker.yaw as u16,
                pitch: marker.pitch,
                roll: i16::from_be_bytes([marker.type_data[0x14], marker.type_data[0x15]]),
            },
        ) {
            let obj_idx = datum_ids.alloc_object_slot_fast(&mut objects, obj);
            datum_ids.set_object_identifier_fast(&mut objects, obj_idx, shifted_id);
            if let Some((flag_type, flag_number)) =
                data.scenery_netgame_flag.get(&pal.tag_id).copied()
            {
                let pal_team = pal.team_index();
                let keep_flag = is_network
                    && flag_type == game_type
                    && (pal_team < 0 || mp_state.team_is_occupied(pal_team));
                if keep_flag {
                    if let Some(circle) = impassable {
                        impassable_scenery.push(circle);
                    }
                    let proj_tag = data.scenery_projectile.get(&pal.tag_id).copied();
                    mp_state.flags.register_flag(
                        obj_idx,
                        proj_tag,
                        pal_team,
                        flag_number,
                        marker_idx,
                        marker.flags,
                        marker.x,
                        marker.y,
                    );
                } else {
                    datum_ids.delete_object_slot_fast(&mut objects, obj_idx);
                }
            } else if let Some(circle) = impassable {
                impassable_scenery.push(circle);
            }
        }
    }
    for (x, y, r) in impassable_scenery {
        mark_cells_for_scenery(&mut data.mesh.mesh, x, y, r);
    }

    for (marker_idx, marker) in data.mesh.mesh.markers.iter().enumerate() {
        if marker.marker_type != MARKER_TYPE_UNIT {
            continue;
        }
        let Some(pal) = find_palette(
            &data.mesh.mesh.palettes,
            MARKER_TYPE_UNIT,
            marker.palette_index,
        ) else {
            continue;
        };
        let mut active = true;
        if marker.flags & 1 != 0 && pal.flags & 8 == 0 {
            active = false;
        }
        if difficulty < marker.difficulty_flags {
            active = false;
        }
        let eff_team = effective_palette_team(pal, data);
        if !active || eff_team < 0 {
            continue;
        }

        let pal_mons_tag = data
            .unit_defs
            .get(&pal.tag_id)
            .map_or(FourCC([0; 4]), |u| u.monster_tag);
        let is_ambient = data
            .monster_defs
            .get(&pal_mons_tag)
            .is_some_and(crate::data::MonsterDef::is_ambient);
        let is_hunting_prey = (pal.flags & 0x20) != 0;

        if is_network && !cooperative {
            if is_hunting_prey {
                if game_type != 12 {
                    continue;
                }
            } else if !is_ambient && !mp_state.team_is_occupied(eff_team) {
                continue;
            }
        }

        let needs_init = (pal.flags & 4 != 0) || (pal.flags & 8 != 0 && marker.flags & 1 != 0);
        let init = if needs_init {
            let found =
                take_initializer(&mut initializers, pal.tag_id, pal_mons_tag, eff_team, data);
            if found.is_none() && pal.flags & 8 != 0 {
                continue;
            }
            found.cloned()
        } else {
            None
        };

        if let Some(mi) = spawn_monster_from_marker(
            data,
            rng,
            marker,
            pal,
            init.as_ref(),
            &mut MonsterSpawnState {
                objects: &mut objects,
                monsters: &mut monsters,
                projectiles: &mut projectiles,
                mons_counters: &mut mons_counters,
                datum_ids: &mut datum_ids,
            },
        ) {
            monsters[mi].marker_index = Some(marker_idx);
            if is_network {
                if mp_state.team_is_occupied(eff_team) && !is_ambient && !is_hunting_prey {
                    let captain = mp_state.team_captain(eff_team);
                    monsters[mi].owner_player = captain;
                    monsters[mi].controllable =
                        captain >= 0 && (pal.flags & 0x1) == 0 && !is_ambient;
                } else {
                    monsters[mi].owner_player = -1;
                    monsters[mi].controllable = false;
                }
            }
        }
    }

    for marker in &data.mesh.mesh.markers {
        if marker.marker_type != MARKER_TYPE_PROJECTILE {
            continue;
        }
        if difficulty < marker.difficulty_flags {
            continue;
        }
        let Some(pal) = find_palette(
            &data.mesh.mesh.palettes,
            MARKER_TYPE_PROJECTILE,
            marker.palette_index,
        ) else {
            continue;
        };
        let Some(proj_def_flags) = data.proj_defs.get(&pal.tag_id).map(|p| p.tag.flags) else {
            continue;
        };
        let spawn = crate::projectiles::ProjectileSpawn {
            x: marker.x,
            y: marker.y,
            z: marker.z,
            facing: marker.yaw as u16,
            vx: 0,
            vy: 0,
            vz: 0,
        };
        if let Some(pi) = crate::projectiles::spawn_projectile_with_id(
            data,
            rng,
            &mut objects,
            &mut projectiles,
            pal.tag_id,
            spawn,
            None,
            Some(&mut datum_ids),
        ) {
            let obj_idx = projectiles[pi].object_index;
            datum_ids.set_object_identifier_fast(&mut objects, obj_idx, marker.marker_id);
            if (marker.flags & 0x4) != 0 {
                projectiles[pi].flags |= 1;
            } else if (proj_def_flags & 0x80) == 0 {
                objects[obj_idx].owner_type = 4;
                objects[obj_idx].dormant_proj_tag = Some(pal.tag_id);
                objects[obj_idx].flags |= crate::physics::OBJ_FLAG_AT_REST | 0x10;
                projectiles[pi].alive = false;
            }
        }
    }

    for (idx, o) in objects.iter_mut().enumerate() {
        o.cell_order = idx as u32;
    }
    datum_ids.next_cell_order = (objects.len() as u32).max(1);
    datum_ids.rebuild_indexes(
        i32::from(data.mesh.mesh.cell_width),
        i32::from(data.mesh.mesh.cell_height),
        &objects,
    );

    if is_network {
        mp_state.init_objective_tracking(&monsters);
        mp_state.init_unit_trading(data);
    }

    SetupResult {
        objects,
        monsters,
        projectiles,
        mons_counters,
        initializers,
        particle_clock,
        datum_ids,
        mp_state,
    }
}
