use super::*;

const MAX_SKMD_ATTACH_DEPTH: usize = 16;

pub(crate) fn draw_skelmodel_instance(
    data: &M3Data,
    rng: &mut M3Rng,
    skmd_tag: Option<FourCC>,
    requested_perm: Option<i16>,
) -> (u16, u16, AttachedSkmdParts) {
    draw_skelmodel_instance_with_part(data, rng, skmd_tag, None, requested_perm)
}

pub(super) fn draw_skelmodel_instance_with_part(
    data: &M3Data,
    rng: &mut M3Rng,
    skmd_tag: Option<FourCC>,
    requested_part: Option<i16>,
    requested_perm: Option<i16>,
) -> (u16, u16, AttachedSkmdParts) {
    draw_skelmodel_instance_inner(data, rng, skmd_tag, requested_part, requested_perm, 0)
}

pub(super) fn draw_skelmodel_instance_inner(
    data: &M3Data,
    rng: &mut M3Rng,
    skmd_tag: Option<FourCC>,
    requested_part: Option<i16>,
    requested_perm: Option<i16>,
    depth: usize,
) -> (u16, u16, AttachedSkmdParts) {
    if depth >= MAX_SKMD_ATTACH_DEPTH {
        return (0, 0, AttachedSkmdParts::new());
    }
    let Some(skmd_id) = skmd_tag else {
        return (0, 0, AttachedSkmdParts::new());
    };
    let Some(skmd) = data.skmd_defs.get(&skmd_id) else {
        return (0, 0, AttachedSkmdParts::new());
    };
    let part_index = match requested_part {
        Some(p) if p >= 0 && (p as usize) < skmd.part_weights.len() => p as usize,
        _ => {
            let total_weight: u32 = skmd
                .part_weights
                .iter()
                .fold(0u32, |acc, &w| acc.saturating_add(u32::from(w)));
            if total_weight > 0 {
                let mut pick = u32::from(rng.draw(SITE_SKMD_PART)) % total_weight;
                let mut chosen = 0usize;
                for (i, &w) in skmd.part_weights.iter().enumerate() {
                    let w32 = u32::from(w);
                    if pick < w32 {
                        chosen = i;
                        break;
                    }
                    pick -= w32;
                }
                chosen
            } else {
                0
            }
        }
    };
    let stack_count = skmd
        .part_txst_tags
        .get(part_index)
        .and_then(|t| *t)
        .and_then(|id| data.txst_stack_counts.get(&id).copied())
        .unwrap_or(1)
        .max(1) as i32;
    let txst_perm = match requested_perm {
        Some(p) if p >= 0 && i32::from(p) < stack_count => p as u16,
        _ => rng.draw_mod(SITE_SKMD_TXST_PERM, stack_count).unwrap_or(0) as u16,
    };
    let mut attached_parts = AttachedSkmdParts::new();
    if let Some(children) = skmd.part_attached_skmds.get(part_index) {
        for &child_id in children {
            let (child_part, _, _) = draw_skelmodel_instance_inner(
                data,
                rng,
                Some(child_id),
                requested_part,
                requested_perm,
                depth + 1,
            );
            attached_parts.push(child_part);
        }
    }
    (part_index as u16, txst_perm, attached_parts)
}

pub(crate) fn build_initial_attached_skmds(
    data: &M3Data,
    skmd_tag: Option<FourCC>,
    skmd_part: u16,
    attached_skmd_parts: &[u16],
) -> Vec<AttachedSkmd> {
    let Some(skmd) = skmd_tag.and_then(|id| data.skmd_defs.get(&id)) else {
        return Vec::new();
    };
    let part_idx = usize::from(skmd_part);
    let Some(tags) = skmd.part_attached_skmds.get(part_idx) else {
        return Vec::new();
    };
    let Some(bones) = skmd.part_attached_skmd_bones.get(part_idx) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(tags.len());
    for i in (0..tags.len()).rev() {
        out.push(AttachedSkmd {
            bone_slot: bones.get(i).copied().unwrap_or(0),
            skmd_tag: tags[i],
            skmd_part: attached_skmd_parts.get(i).copied().unwrap_or(0),
        });
    }
    out
}

pub(crate) fn skmd_scaled_bounds(
    data: &M3Data,
    skmd_tag: Option<FourCC>,
    part_idx: u16,
    scale: i16,
) -> (i16, i16, i16) {
    let Some((r, min_z, max_z)) = skmd_tag
        .and_then(|id| data.skmd_defs.get(&id))
        .and_then(|s| s.part_bounds.get(usize::from(part_idx)).copied())
    else {
        return (0, 0, 0);
    };
    let s = i32::from(scale);
    (
        ((r.wrapping_mul(s)) >> 8) as i16,
        ((min_z.wrapping_mul(s)) >> 8) as i16,
        ((max_z.wrapping_mul(s)) >> 8) as i16,
    )
}

pub(super) struct ObjectSpawnSpec<'a> {
    pub object_tag: Option<FourCC>,
    pub skmd_tag: Option<FourCC>,
    pub marker: &'a MarkerEntry,
    pub facing: u16,
    pub scale: i16,
    pub from_init: bool,
}

pub(super) fn spawn_object(data: &M3Data, rng: &mut M3Rng, spec: ObjectSpawnSpec<'_>) -> M3Object {
    let ObjectSpawnSpec {
        object_tag,
        skmd_tag,
        marker,
        facing,
        scale,
        from_init,
    } = spec;
    let req = if from_init { Some(0) } else { None };
    let (skmd_part, txst_perm, attached_skmd_parts) =
        draw_skelmodel_instance_with_part(data, rng, skmd_tag, req, req);
    let obj_def = object_tag.and_then(|id| data.object_defs.get(&id));
    let radius = if let Some(def) = obj_def {
        let delta = if def.radius_range > 0 {
            rng.draw_scaled(SITE_OBJECT_RADIUS, i32::from(def.radius_range)) as i16
        } else {
            0
        };
        def.radius.wrapping_add(delta)
    } else {
        0
    };
    let max_x = ((i32::from(data.mesh.mesh.cell_width) << 9) - 1).max(0);
    let max_y = ((i32::from(data.mesh.mesh.cell_height) << 9) - 1).max(0);
    let x = marker.x.clamp(0, max_x);
    let y = marker.y.clamp(0, max_y);
    let ground_z = get_mesh_height(&data.mesh.mesh, x, y, MeshHeightMode::Physical);
    let z = marker.z;
    let hover_height = if obj_def.is_some_and(|d| (d.flags & OBJE_FLAG_FOLLOWS_GROUND) != 0) {
        let surf_z = get_mesh_height(&data.mesh.mesh, x, y, MeshHeightMode::Surface);
        z.wrapping_sub(surf_z) as i16
    } else {
        0
    };
    let (col_radius, min_z, max_z) = skmd_scaled_bounds(data, skmd_tag, skmd_part, scale);
    let is_skeletal = skmd_tag.is_some_and(|id| data.skmd_defs.contains_key(&id));
    let mut flags = 0u32;
    let cell = crate::physics::mesh_cell(&data.mesh.mesh, x >> 9, y >> 9);
    if z < i32::from(cell.media_height) && (cell.flags & 0x1800) != 0 {
        let px = ((x >> 6) << 6) + 0x20;
        let py = ((y >> 6) << 6) + 0x20;
        let phys = get_mesh_height(&data.mesh.mesh, px, py, MeshHeightMode::Physical);
        let media = get_mesh_height(&data.mesh.mesh, px, py, MeshHeightMode::Media);
        if phys < media {
            flags |= crate::physics::OBJ_FLAG_IN_MEDIA;
            if z + i32::from(max_z) < i32::from(cell.media_height) {
                flags |= crate::physics::OBJ_FLAG_SUBMERGED;
            }
        }
    }
    M3Object {
        object_tag,
        skmd_tag,
        is_skeletal,
        x,
        y,
        z,
        vx: 0,
        vy: 0,
        vz: 0,
        height_above_mesh: z.wrapping_sub(ground_z) as i16,
        facing,
        pitch: 0,
        roll: 0,
        scale,
        radius,
        vitality: radius,
        max_vitality: radius,
        col_radius,
        min_z,
        max_z,
        hover_height,
        fade_counter: -1,
        owner_object: None,
        attached_object: None,
        identifier: 0,
        owner_type: 0,
        owner_index: None,
        dormant_proj_tag: None,
        dormant_visual_owner: None,
        active_proj_tag: None,
        scenery_tag: None,
        scenery_impassable: false,
        animating_scenery: false,
        sway: false,
        skmd_part,
        attached_skmds: build_initial_attached_skmds(
            data,
            skmd_tag,
            skmd_part,
            &attached_skmd_parts,
        ),
        attached_skmd_parts,
        txst_perm,
        flags,
        activation_flags: 0,
        current_state: -1,
        current_anim: None,
        current_frame: -1,
        prev_anim: None,
        prev_frame: -1,
        anim_speed: 0x10000,
        anim_accum: 0,
        blend_weight: 0.0,
        blend_duration: 0.1,
        anim_just_changed: false,
        anim_finished: false,
        anim_origin: [marker.x, marker.y, z],
        anim_prev_facing: facing,
        cell_order: 0,
        generation: 1,
        skelmodel_id: 0,
        artifact_charges: -1,
    }
}

pub(super) fn find_palette(
    palettes: &[MarkerPaletteEntry],
    marker_type: i16,
    palette_index: i16,
) -> Option<&MarkerPaletteEntry> {
    let idx = usize::try_from(palette_index).ok()?;
    palettes
        .iter()
        .filter(|p| p.marker_type == marker_type)
        .nth(idx)
}

pub(super) fn take_initializer<'a>(
    initializers: &'a mut [InitializerSlot],
    unit_tag: FourCC,
    monster_tag: FourCC,
    team_index: i16,
    data: &M3Data,
) -> Option<&'a M3MonsterInitializer> {
    if (data.film.header.game_options_flags & 0x20) == 0 {
        return None;
    }
    let players = &data.film.header.players;
    let matching_team = |pid: u32| {
        if players.is_empty() {
            team_index == 0 && pid == 0
        } else {
            players
                .get(pid as usize)
                .is_some_and(|p| p.team == team_index)
        }
    };
    let mut best: Option<usize> = None;
    for (idx, slot) in initializers.iter().enumerate() {
        if slot.used {
            continue;
        }
        if slot.init.unit_tag != unit_tag && slot.init.monster_tag != monster_tag {
            continue;
        }
        if !data
            .unit_defs
            .get(&slot.init.unit_tag)
            .is_some_and(|u| data.monster_defs.contains_key(&u.monster_tag))
        {
            continue;
        }
        if !matching_team(slot.init.player_id) {
            continue;
        }
        if let Some(b) = best {
            if (slot.init.experience as i8) > (initializers[b].init.experience as i8) {
                best = Some(idx);
            }
        } else {
            best = Some(idx);
        }
    }
    let idx = best?;
    initializers[idx].used = true;
    Some(&initializers[idx].init)
}

pub(super) fn should_place_scenery(marker: &MarkerEntry, difficulty: i16) -> bool {
    difficulty >= marker.difficulty_flags
}

pub(crate) type ImpassableCircle = (i32, i32, i32);

#[derive(Debug, Clone, Copy)]
pub(crate) struct SceneryPlacement {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub yaw: u16,
    pub pitch: i16,
    pub roll: i16,
}

pub(crate) fn spawn_scenery_object(
    data: &M3Data,
    rng: &mut M3Rng,
    scen_tag: FourCC,
    place: SceneryPlacement,
) -> Option<(M3Object, Option<ImpassableCircle>)> {
    let SceneryPlacement {
        x,
        y,
        z,
        yaw,
        pitch,
        roll,
    } = place;
    let scen = data.scenery_defs.get(&scen_tag)?;
    let scale = if let Some(obj) = scen.object_tag.and_then(|id| data.object_defs.get(&id)) {
        let delta = if obj.scale_range > 0 {
            rng.draw_scaled(SITE_SCENERY_SCALE, i32::from(obj.scale_range)) as i16
        } else {
            0
        };
        obj.scale.wrapping_add(delta)
    } else {
        0
    };
    let (facing, final_pitch) = if scen.flags & SCENERY_FLAG_RANDOM_FACING != 0 {
        (rng.draw(SITE_SCENERY_FACING), 0)
    } else {
        (yaw, pitch)
    };
    let marker = MarkerEntry {
        flags: 0,
        marker_type: MARKER_TYPE_SCENERY,
        palette_index: 0,
        marker_id: 0,
        difficulty_flags: 0,
        x,
        y,
        z,
        yaw: facing as i16,
        pitch: 0,
        roll: 0,
        type_data: [0; 32],
    };
    let mut obj = spawn_object(
        data,
        rng,
        ObjectSpawnSpec {
            object_tag: scen.object_tag,
            skmd_tag: scen.intact_skmd,
            marker: &marker,
            facing,
            scale,
            from_init: false,
        },
    );
    obj.pitch = final_pitch;
    obj.roll = roll;
    if let Some(&proj_tag) = data.scenery_projectile.get(&scen_tag) {
        obj.owner_type = 4;
        obj.dormant_proj_tag = Some(proj_tag);
    } else {
        obj.owner_type = 1;
    }
    obj.scenery_tag = Some(scen_tag);
    obj.sway = (scen.flags & 0x0c00) == 0x0c00;
    obj.flags |= crate::physics::OBJ_FLAG_AT_REST | crate::physics::OBJ_FLAG_ON_GROUND;
    if (scen.flags & 0x400) != 0 {
        crate::monsters::pick_skan_animation(data, rng, &mut obj, scen.sequence_index, 0x10000);
    }
    if (scen.flags & 0x40) != 0 {
        obj.animating_scenery = true;
    }
    if (scen.flags & 0x1) != 0 {
        obj.flags |= crate::physics::OBJ_FLAG_COLLIDABLE;
    }
    if (scen.flags & 0x2000) != 0 {
        obj.activation_flags |= 0x08;
    }
    if (scen.flags & 0x4000) != 0 {
        obj.activation_flags |= 0x10;
    }
    if (scen.flags & 0x8000) != 0 {
        obj.activation_flags |= 0x20;
    }
    let impassable = if (scen.flags & 0x80) != 0 {
        obj.scenery_impassable = true;
        let r = if (scen.flags & 0x400) != 0 {
            i32::from(obj.col_radius)
        } else {
            i32::from(obj.radius)
        };
        Some((obj.x, obj.y, r))
    } else {
        None
    };
    Some((obj, impassable))
}

pub(super) fn jitter_movement_speed(base_speed: i16, rng: &mut M3Rng) -> i16 {
    let half_range = ((i32::from(base_speed).wrapping_mul(7)) as u32 >> 8) as i16;
    let span = i32::from(half_range) * 2;
    let jitter = if span > 0 {
        rng.draw_scaled(SITE_MONSTER_SPEED_JITTER, span) as i16
    } else {
        0
    };
    jitter.wrapping_sub(half_range).wrapping_add(base_speed)
}

pub(crate) struct MonsterSpawnState<'a> {
    pub objects: &'a mut Vec<M3Object>,
    pub monsters: &'a mut Vec<M3Monster>,
    pub projectiles: &'a mut Vec<crate::projectiles::M3Projectile>,
    pub mons_counters: &'a mut HashMap<FourCC, i16>,
    pub datum_ids: &'a mut DatumIds,
}

pub(crate) fn spawn_monster_from_marker(
    data: &M3Data,
    rng: &mut M3Rng,
    marker: &MarkerEntry,
    pal: &MarkerPaletteEntry,
    init: Option<&M3MonsterInitializer>,
    state: &mut MonsterSpawnState<'_>,
) -> Option<usize> {
    let MonsterSpawnState {
        objects,
        monsters,
        projectiles,
        mons_counters,
        datum_ids,
    } = state;
    let unit_tag = init.map_or(pal.tag_id, |i| i.unit_tag);
    let unit = data.unit_defs.get(&unit_tag)?;
    let mons = data.monster_defs.get(&unit.monster_tag)?;

    let scale = if let Some(obj) = mons.object_tag.and_then(|id| data.object_defs.get(&id)) {
        let delta = if obj.scale_range > 0 {
            rng.draw_scaled(SITE_MONSTER_SCALE, i32::from(obj.scale_range)) as i16
        } else {
            0
        };
        obj.scale.wrapping_add(delta)
    } else {
        0
    };

    let unit_perm_count = unit.flags_or_version as i32;
    let unit_perm = if unit_perm_count > 0 {
        if let Some(i) = init.filter(|i| {
            let p = i32::from(i.permutation as i8);
            (0..unit_perm_count).contains(&p)
        }) {
            i.permutation
        } else {
            rng.draw_mod(SITE_MONSTER_UNIT_PERM, unit_perm_count)
                .unwrap_or(0) as u8
        }
    } else {
        0x1f
    };

    let facing = marker.yaw as u16;
    let mut obj = spawn_object(
        data,
        rng,
        ObjectSpawnSpec {
            object_tag: mons.object_tag,
            skmd_tag: mons.skmd_tag,
            marker,
            facing,
            scale,
            from_init: init.is_some(),
        },
    );
    obj.pitch = marker.pitch;
    obj.roll = i16::from_be_bytes([marker.type_data[0x14], marker.type_data[0x15]]);
    let reuse_slot = monsters.iter().position(|m| m.identifier == 0);
    let mi = reuse_slot.unwrap_or(monsters.len());
    obj.owner_type = 2;
    obj.owner_index = Some(mi);
    obj.flags |= crate::physics::OBJ_FLAG_ON_GROUND;
    if mons
        .object_tag
        .and_then(|id| data.object_defs.get(&id))
        .is_some_and(|d| (d.flags & crate::physics::OBJE_FLAG_NO_OBJ_COLLISION) == 0)
    {
        obj.flags |= crate::physics::OBJ_FLAG_COLLIDABLE;
    }
    if (mons.flags & crate::data::MONS_DEF_FLAG_PASSES_OVER) != 0 {
        obj.flags |= 0x2000;
    }
    if (mons.flags & crate::data::MONS_DEF_FLAG_FLOATS) != 0 {
        obj.flags |= crate::physics::OBJ_FLAG_FLOATS | 0x800;
    }
    let mut flags = 0u32;
    let mut flags2 = 0u32;
    if (pal.flags & 0x1) != 0 {
        flags |= crate::monsters::MONS_FLAG_UNCONTROLLABLE;
        flags2 |= 0x2;
    }
    if (marker.flags & 0x10) != 0 {
        flags2 |= 0x800;
    }
    if (pal.flags & 0x10) != 0 {
        flags2 |= 0x1000;
    }
    if (pal.flags & 0x20) != 0 {
        flags2 |= 0x2000;
    }
    if (mons.flags & crate::data::MONS_DEF_FLAG_CANNOT_BE_AUTOTARGETED) != 0 {
        flags2 |= 0x10;
    }
    obj.cell_order = datum_ids.alloc_cell_order();
    let object_index = datum_ids.alloc_object_slot_fast(objects, obj);

    let ammo_min = mons.i16_at(0x74);
    let ammo_delta = mons.i16_at(0x76);
    let ammo_remaining = ammo_min.wrapping_add(if ammo_delta > 0 {
        rng.draw_scaled(SITE_MONSTER_COUNTER_STEP, i32::from(ammo_delta)) as i16
    } else {
        0
    }) as i8;

    let movement_speed = jitter_movement_speed(mons.i16_at(0x7e), rng);

    let counter = mons_counters.entry(unit.monster_tag).or_insert(-1);
    if *counter < 0 {
        *counter = (rng.draw(SITE_MONSTER_COUNTER_INIT) & 0x7fff) as i16;
    }
    *counter = (rng.draw(SITE_MONSTER_COUNTER_STEP) & 0x7fff) as i16;

    let identifier =
        assign_monster_identifier(&mut datum_ids.next_monster_id, monsters, marker.marker_id);
    let team = effective_palette_team(pal, data);
    let new_monster = M3Monster {
        identifier,
        unit_tag,
        monster_tag: unit.monster_tag,
        object_index,
        team,
        owner_player: if team == 0 { 0 } else { -1 },
        marker_index: None,
        flags,
        flags2,
        desired_facing: 0,
        goal_facing: 0,
        action: crate::monsters::ACTION_STANDING,
        sub_action: 0x20,
        field_0f: 0,
        blocked_ticks: 0,
        dist_to_dest: 0,
        waypoint_count: 0,
        waypoint_index: 0,
        waypoints: Vec::new(),
        has_path: false,
        dest_x: marker.x,
        dest_y: marker.y,
        path_dest_x: marker.x,
        path_dest_y: marker.y,
        timer_b2: -1,
        mana: mons.i16_at(0x214),
        ammo_remaining,
        movement_speed,
        field_df: 0,
        confusion_timer: 0,
        idle_timer: 0,
        alive: true,
        target: None,
        formation_id: 0,
        formation_type: -1,
        formation_slot: -1,
        formation_facing: 0,
        attack_index: -1,
        attack_cooldown: 0,
        attack_vel: 0,
        attack_flight_time: 0,
        attack_pitch: 0,
        attack_target_pos: None,
        guard_pos: None,
        special_requested: false,
        kills: 0,
        damage_dealt: 0,
        damage_taken: 0,
        experience: init.map_or(0, |i| i16::from(i.experience as i8)),
        levels_survived: init.map_or(0, |i| i.field_8f_plus_one),
        unit_perm,
        name_index: init.map_or(0, |i| i.name_index),
        custom_name: init.map_or_else(String::new, |i| i.name.clone()),
        last_attacker: None,
        controllable: pal.team_index() == 0 && (pal.flags & 0x1) == 0 && !mons.is_ambient(),
        is_winning_team: false,
        map_action_waypoint_reached: false,
        map_action_index: None,
        pickup_object: None,
        pickup_object_gen: 0,
        carried_object: None,
        carried_artifact: None,
        cell_impassability_flags: crate::monsters::build_cell_impassability_flags(
            &data.mesh.mesh,
            mons.impassable_mask(),
            objects[object_index].x,
            objects[object_index].y,
        ),
    };
    if let Some(slot) = reuse_slot {
        monsters[slot] = new_monster;
    } else {
        monsters.push(new_monster);
    }

    crate::monsters::set_monster_action(
        data,
        rng,
        objects,
        monsters,
        mi,
        crate::monsters::ACTION_STANDING,
        0,
    );

    if rng.draw(SITE_MONSTER_LEFT_HANDED) < mons.left_handed_fraction {
        objects[object_index].flags |= 0x20000;
    }

    if mons.ambient_life_tag == Some(AMBIENT_LIFE_SOAR) {
        let surf_z = get_mesh_height(
            &data.mesh.mesh,
            objects[object_index].x,
            objects[object_index].y,
            MeshHeightMode::Surface,
        );
        let r = rng.draw(SITE_MONSTER_SOARING);
        let hover = 0x500 + ((i32::from(r) << 9) >> 16);
        objects[object_index].z = surf_z + hover;
        objects[object_index].hover_height = hover as i16;
    }
    if mons.ambient_life_tag.is_none()
        && let Some(tgt) = crate::combat::find_nearest_target(data, objects, monsters, mi, None)
    {
        crate::combat::set_monster_target(data, objects, monsters, mi, tgt, 0xa);
    }
    if (marker.flags & 0x4) != 0 {
        let mut team_stats = HashMap::new();
        let mut ctx = crate::ctx::M3SimCtx {
            tick: 0,
            data,
            rng,
            objects,
            monsters,
            projectiles,
            explosions: None,
            team_stats: &mut team_stats,
            visual_events: None,
            sound: None,
            mesh_effects: None,
            datum_ids: Some(datum_ids),
            fire: None,
            scenery_grid: None,
        };
        crate::projectiles::kill_monster_ctx(&mut ctx, mi, 0x2e, None, None);
        datum_ids.delete_object_slot_fast(objects, object_index);
        monsters[mi].alive = false;
        monsters[mi].identifier = 0;
        if reuse_slot.is_none() && mi + 1 == monsters.len() {
            monsters.pop();
        }
        return None;
    }
    if (marker.flags & 0x8) != 0 {
        objects[object_index].flags |= crate::physics::OBJ_FLAG_INACTIVE;
        monsters[mi].flags |= crate::monsters::MONS_FLAG_INACTIVE;
    }
    Some(mi)
}

pub(crate) fn spawn_monster_by_marker_id(
    data: &M3Data,
    rng: &mut M3Rng,
    marker_id: i16,
    state: &mut MonsterSpawnState<'_>,
) -> Option<usize> {
    spawn_monster_by_marker_id_with_inits(data, rng, marker_id, &mut [], state)
}

pub(super) fn effective_palette_team(pal: &MarkerPaletteEntry, data: &M3Data) -> i16 {
    if (pal.flags & 0x10) != 0 {
        data.film.header.players.first().map_or(0, |p| p.team)
    } else {
        pal.team_index()
    }
}

pub(crate) fn spawn_monster_by_marker_id_with_inits(
    data: &M3Data,
    rng: &mut M3Rng,
    marker_id: i16,
    initializers: &mut [InitializerSlot],
    state: &mut MonsterSpawnState<'_>,
) -> Option<usize> {
    let marker = data
        .mesh
        .mesh
        .markers
        .iter()
        .find(|m| m.marker_type == MARKER_TYPE_UNIT && m.marker_id == marker_id)?;
    let pal = find_palette(
        &data.mesh.mesh.palettes,
        MARKER_TYPE_UNIT,
        marker.palette_index,
    )?;
    let eff_team = effective_palette_team(pal, data);
    if eff_team < 0 || data.film.header.difficulty < marker.difficulty_flags {
        return None;
    }
    let pal_mons_tag = data
        .unit_defs
        .get(&pal.tag_id)
        .map_or(FourCC([0; 4]), |u| u.monster_tag);
    let init = if (pal.flags & 4) != 0 {
        take_initializer(initializers, pal.tag_id, pal_mons_tag, eff_team, data).cloned()
    } else {
        None
    };
    spawn_monster_from_marker(data, rng, marker, pal, init.as_ref(), state)
}
