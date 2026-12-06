use super::*;

pub fn set_monster_action(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    mut action: u8,
    mut sub_action: u8,
) {
    let obj_idx = monsters[mi].object_index;
    let mons_tag = monsters[mi].monster_tag;
    let Some(mons_def) = data.monster_defs.get(&mons_tag) else {
        return;
    };
    let is_skeletal = objects[obj_idx].is_skeletal;

    if (monsters[mi].flags & MONS_FLAG_IMMOVABLE) != 0 && action == ACTION_MOVING {
        action = if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0 {
            ACTION_TURNING_TO_MOVE
        } else {
            ACTION_STANDING
        };
    }

    if (objects[obj_idx].flags & 0x80_0000) != 0 {
        if action == ACTION_MOVING {
            return;
        }
        objects[obj_idx].flags &= !0x80_0000;
    }

    let mut clear_path = false;
    let mut clear_target = false;
    let mut anim_speed_fixed: i32 = 0x10000;
    let mut state_index: i16 = -1;

    match action {
        ACTION_STANDING => {
            clear_path = true;
            clear_target = true;
            let r = rng.draw(SITE_MONSTER_SET_ACTION_IDLE);
            let spd = ((i32::from(r) << 7) >> 16) + 0xc0;
            anim_speed_fixed = spd << 8;
            sub_action = 0x20;
            state_index = mons_def.i16_at(0x08);
            monsters[mi].idle_timer = spd as i16;
        }
        ACTION_CELEBRATING => {
            let r = rng.draw(SITE_MONSTER_SET_ACTION_CELEBRATE);
            let spd = ((i32::from(r) << 7) >> 16) + 0xc0;
            anim_speed_fixed = spd << 8;
            state_index = mons_def.i16_at(0x34);
            monsters[mi].flags |= 0x0200_0000;
            clear_path = true;
            clear_target = true;
        }
        ACTION_TAUNTING => {
            let r = rng.draw(SITE_MONSTER_SET_ACTION_TAUNT);
            let spd = ((i32::from(r) << 7) >> 16) + 0xc0;
            anim_speed_fixed = spd << 8;
            state_index = mons_def.i16_at(0x32);
            clear_path = true;
            clear_target = true;
        }
        ACTION_MOVING | ACTION_TURNING_TO_ATTACK => {
            state_index = mons_def.i16_at(0x0e);
        }
        ACTION_TURNING => {
            let mut diff = objects[obj_idx]
                .facing
                .wrapping_sub(monsters[mi].desired_facing);
            if (objects[obj_idx].flags & 0x20000) != 0 {
                diff = diff.wrapping_neg();
            }
            let slot = if diff > 0x8000 { 5 } else { 6 };
            state_index = mons_def.i16_at(0x08 + slot * 2);
        }
        ACTION_TURNING_TO_MOVE => {
            state_index = mons_def.i16_at(0x18);
        }
        ACTION_ATTACKING => {
            if let Some(atk) = mons_def.attacks.get(usize::from(sub_action)) {
                if is_skeletal {
                    state_index = i16::from(atk.skan_state);
                }
                monsters[mi].blocked_ticks = atk.repetitions;
            }
            clear_path = true;
        }
        ACTION_FLINCHING => {
            state_index = mons_def.i16_at(0x1a);
        }
        ACTION_PICKING_UP => {
            state_index = mons_def.i16_at(0x2e);
        }
        ACTION_FALLING_11 | ACTION_FALLING_12 => {
            state_index = mons_def.i16_at(0x0c);
        }
        ACTION_DYING => {
            if is_skeletal {
                state_index = mons_def.i16_at(0x36);
            }
            monsters[mi].flags &= !0x0400_0000;
            if mons_def.u16_at(0x72) == 0 {
                monsters[mi].flags |= 0x0400_0000;
            }
            monsters[mi].timer_b2 = 0x4b;
        }
        ACTION_DEAD => {
            state_index = mons_def.i16_at(0x1c);
            monsters[mi].timer_b2 = 0x636;
        }
        ACTION_ACTION_15 => {
            monsters[mi].timer_b2 = 0x2d;
        }
        ACTION_ACTION_16 => {
            state_index = mons_def.i16_at(0x36);
            monsters[mi].timer_b2 = 0x1e;
        }
        ACTION_ACTION_17 => {
            state_index = match sub_action {
                0x18 => mons_def.i16_at(0x1e),
                0x19 => mons_def.i16_at(0x20),
                0x1a => mons_def.i16_at(0x22),
                _ => mons_def.i16_at(0x1c),
            };
        }
        _ => {}
    }

    if (monsters[mi].flags & 0x0100_0000) != 0 {
        clear_path = true;
        clear_target = true;
    }

    monsters[mi].flags &= !0x0002_0000;
    if clear_path {
        monsters[mi].waypoint_count = 0;
        monsters[mi].has_path = false;
        monsters[mi].flags &= !0xa0;
    }
    if clear_target {
        monsters[mi].flags = (monsters[mi].flags & 0xde7e_ffe0) | 0x8000;
        monsters[mi].special_requested = false;
        monsters[mi].flags2 &= 0xffff_7ddf;
        monsters[mi].target = None;
        monsters[mi].attack_target_pos = None;
    }

    monsters[mi].action = action;
    monsters[mi].sub_action = sub_action;
    objects[obj_idx].vx = 0;
    objects[obj_idx].vy = 0;
    objects[obj_idx].vz = 0;

    if is_skeletal {
        if state_index < 0 {
            state_index = mons_def.i16_at(0x08);
        }
        if state_index >= 0 {
            set_object_skan_animation(
                data,
                rng,
                &mut objects[obj_idx],
                state_index,
                anim_speed_fixed,
            );
        }
    }

    if (mons_def.flags & 0x4000) != 0 {
        if (ACTION_MOVING..=ACTION_TURNING).contains(&action) {
            objects[obj_idx].flags &= !crate::physics::OBJ_FLAG_COLLIDABLE;
        } else {
            objects[obj_idx].flags |= crate::physics::OBJ_FLAG_COLLIDABLE;
        }
    }
}

pub fn set_most_appropriate_monster_action(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    let mut next_action = ACTION_STANDING;
    let mut sub_action = 0u8;

    if (monsters[mi].flags & 0x0100_0000) != 0 {
        monsters[mi].flags &= 0xfeff_fff6;
        monsters[mi].waypoint_count = 0;
        next_action = ACTION_STANDING;
    } else if monsters[mi].is_winning_team
        && data
            .monster_defs
            .get(&monsters[mi].monster_tag)
            .is_some_and(|d| d.monster_class() != 5)
        && (monsters[mi].flags & 0x0200_0000) == 0
    {
        next_action = ACTION_CELEBRATING;
    } else if (monsters[mi].flags & MONS_FLAG_PICKUP_GOAL) != 0
        || (monsters[mi].flags2 & 0x30000) != 0
    {
        next_action = ACTION_MOVING;
    } else if (monsters[mi].flags & MONS_FLAG_CHASING) != 0 {
        if (monsters[mi].flags & 0x0010_0000) == 0 {
            next_action = ACTION_TURNING_TO_MOVE;
        } else {
            next_action = ACTION_MOVING;
            let cur = monsters[mi].action;
            if cur != ACTION_TURNING && cur != ACTION_MOVING {
                monsters[mi].flags =
                    (monsters[mi].flags | MONS_FLAG_RECALC_PATH) & !MONS_FLAG_AT_DEST;
            }
        }
    } else if monsters[mi].waypoint_count > 0
        && monsters[mi].waypoint_count > monsters[mi].waypoint_index
    {
        next_action = ACTION_MOVING;
        let cur = monsters[mi].action;
        if cur != ACTION_TURNING && cur != ACTION_MOVING {
            monsters[mi].flags = (monsters[mi].flags | MONS_FLAG_RECALC_PATH) & !MONS_FLAG_AT_DEST;
        }
    } else if let Some(enemy_idx) =
        crate::combat::find_nearby_ally_target(data, objects, monsters, mi)
        && crate::combat::set_monster_target(data, objects, monsters, mi, enemy_idx, 0x2)
    {
        monsters[mi].flags = (monsters[mi].flags | MONS_FLAG_RECALC_PATH) & !MONS_FLAG_AT_DEST;
        next_action = ACTION_MOVING;
    }

    if next_action == ACTION_MOVING {
        match monsters[mi].action {
            ACTION_MOVING => sub_action = monsters[mi].sub_action,
            ACTION_TURNING if (monsters[mi].flags2 & 0x400) != 0 => sub_action = 0x15,
            _ => {}
        }
    }

    set_monster_action(data, rng, objects, monsters, mi, next_action, sub_action);
}

pub fn advance_monster_waypoint(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    advance_monster_waypoint_with_ma(0, data, rng, objects, monsters, mi, None);
}

pub(super) fn advance_monster_waypoint_with_ma(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    map_actions: Option<&mut crate::map_actions::MapActionRuntime>,
) {
    monsters[mi].flags &= !MONS_FLAG_TEMP_DEST;
    monsters[mi].flags2 &= !0x200;

    if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) == 0 {
        monsters[mi].flags &= !MONS_FLAG_CHASING;
    }

    if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0 {
        set_monster_action(data, rng, objects, monsters, mi, ACTION_TURNING_TO_MOVE, 0);
        monsters[mi].flags = (monsters[mi].flags | MONS_FLAG_CHASING) & !MONS_FLAG_AT_DEST;
        return;
    }

    let wp_count = monsters[mi].waypoint_count;
    if wp_count <= 1 {
        monsters[mi].flags &= !(MONS_FLAG_LOOP_WAYPOINTS | MONS_FLAG_REVERSE_WAYPOINTS);
    }

    if (monsters[mi].flags & MONS_FLAG_REVERSE_WAYPOINTS) != 0 {
        let next_idx = monsters[mi].waypoint_index.wrapping_sub(1);
        if next_idx < 0 {
            monsters[mi].waypoint_index = 1;
            monsters[mi].flags &= !MONS_FLAG_REVERSE_WAYPOINTS;
        } else {
            monsters[mi].waypoint_index = next_idx;
        }
        monsters[mi].flags = (monsters[mi].flags | MONS_FLAG_RECALC_PATH) & !MONS_FLAG_AT_DEST;
        return;
    }

    let next_idx = monsters[mi].waypoint_index.wrapping_add(1);
    if next_idx < wp_count {
        monsters[mi].waypoint_index = next_idx;
        monsters[mi].flags = (monsters[mi].flags | MONS_FLAG_RECALC_PATH) & !MONS_FLAG_AT_DEST;
        return;
    }

    if (monsters[mi].flags & MONS_FLAG_LOOP_WAYPOINTS) != 0 {
        if (monsters[mi].flags & MONS_FLAG_PINGPONG_WAYPOINTS) != 0 {
            monsters[mi].flags |= MONS_FLAG_REVERSE_WAYPOINTS;
            monsters[mi].waypoint_index = wp_count.wrapping_sub(2);
        } else {
            monsters[mi].waypoint_index = 0;
        }
        monsters[mi].flags = (monsters[mi].flags | MONS_FLAG_RECALC_PATH) & !MONS_FLAG_AT_DEST;
        return;
    }

    monsters[mi].waypoint_index = next_idx;
    monsters[mi].waypoint_count = 0;
    if (monsters[mi].flags & MONS_FLAG_MAP_ACTION_MOVE) != 0 {
        monsters[mi].map_action_waypoint_reached = true;
        if let Some(action_idx) = monsters[mi].map_action_index
            && let Some(ma) = map_actions
        {
            ma.set_action_success(action_idx, tick as i32, rng);
        }
    }

    if (monsters[mi].flags & MONS_FLAG_FACE_GOAL) != 0 {
        monsters[mi].desired_facing = monsters[mi].goal_facing;
        set_monster_action(data, rng, objects, monsters, mi, ACTION_TURNING, 0);
    } else {
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
    }
    monsters[mi].flags &= !(MONS_FLAG_FACE_GOAL | MONS_FLAG_MAP_ACTION_MOVE);
}

pub fn monster_could_pick_up_object(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
    obj_idx: usize,
    obj_gen: u32,
) -> u32 {
    let Some(obj) = objects.get(obj_idx) else {
        return 0;
    };
    if (obj.flags & OBJ_FLAG_INACTIVE) != 0 || obj.generation != obj_gen || (obj.flags & 0x200) != 0
    {
        return 0;
    }
    if (obj.flags & 0x10_0000) != 0 {
        return 3;
    }
    let mut proj_tag = match obj.owner_type {
        4 => obj.dormant_proj_tag,
        3 => obj.active_proj_tag,
        _ => None,
    };
    let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag) else {
        return 0;
    };
    let mut result = 0u32;
    let mut tried_secondary = false;
    while let Some(ptag) = proj_tag {
        let Some(proj_def) = data.proj_defs.get(&ptag) else {
            break;
        };
        if mons_def.proj_ammo == Some(ptag)
            && i16::from(monsters[mi].ammo_remaining) < mons_def.i16_at(0x19a)
        {
            result |= 5;
            break;
        }
        if monsters[mi].carried_object.is_none() {
            let carry_class = mons_def.i16_at(0x8a);
            if carry_class != -1 && carry_class == proj_def.i16_at(0x26) {
                result |= 1;
                break;
            }
            if let Some(arti_tag) = proj_def.artifact_tag()
                && let Some(arti_def) = data.artifact_defs.get(&arti_tag)
                && (arti_def.monster_tag.is_none()
                    || arti_def.monster_tag == Some(monsters[mi].monster_tag))
            {
                result |= 1;
                break;
            }
        }
        if tried_secondary {
            proj_tag = None;
        } else {
            proj_tag = proj_def.tag.secondary_projectile;
            tried_secondary = true;
            result = 8;
        }
    }
    if (result & 1) == 0 { 0 } else { result }
}

pub fn set_monster_pick_up_object_index(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    target_obj_idx: usize,
) {
    let Some(target_gen) = objects.get(target_obj_idx).map(|o| o.generation) else {
        return;
    };
    if monster_could_pick_up_object(data, objects, monsters, mi, target_obj_idx, target_gen) == 0 {
        return;
    }
    let obj_idx = monsters[mi].object_index;
    objects[obj_idx].flags &= !0x80_0000;
    monsters[mi].flags2 &= 0xfffc_f9ff;
    monsters[mi].flags = (monsters[mi].flags & 0x7f07_ff62) | 0x4022;
    monsters[mi].pickup_object = Some(target_obj_idx);
    monsters[mi].pickup_object_gen = target_gen;
    monsters[mi].attack_target_pos = None;
    monsters[mi].guard_pos = None;
    monsters[mi].special_requested = false;
    monsters[mi].waypoint_count = 0;
}

pub fn monster_can_activate_object(objects: &[M3Object], obj_idx: usize, activate: bool) -> bool {
    let Some(obj) = objects.get(obj_idx) else {
        return false;
    };
    if (obj.flags & OBJ_FLAG_INACTIVE) != 0 {
        return false;
    }
    if !activate {
        (obj.activation_flags & 0x30) == 0x30
    } else {
        (obj.activation_flags & 0x20) == 0 && (obj.activation_flags & 0x08) != 0
    }
}

pub fn set_monster_activate_object_index(
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    target_obj_idx: usize,
    activate: bool,
) {
    let Some(target_gen) = objects.get(target_obj_idx).map(|o| o.generation) else {
        return;
    };
    if !monster_can_activate_object(objects, target_obj_idx, activate) {
        return;
    }
    let obj_idx = monsters[mi].object_index;
    objects[obj_idx].flags &= !0x0080_0000;
    monsters[mi].flags = (monsters[mi].flags & 0x7f07_bf62) | 0x22;
    let act_bit = if activate { 0x10000 } else { 0x20000 };
    monsters[mi].flags2 = (monsters[mi].flags2 & 0xfffc_f9ff) | act_bit;
    monsters[mi].pickup_object = Some(target_obj_idx);
    monsters[mi].pickup_object_gen = target_gen;
    monsters[mi].attack_target_pos = None;
    monsters[mi].guard_pos = None;
    monsters[mi].special_requested = false;
    monsters[mi].waypoint_count = 0;
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_pickup_result(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    projectiles: &mut [crate::projectiles::M3Projectile],
    mi: usize,
    tidx: usize,
    kind: u32,
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
) {
    if objects[tidx].owner_type == 3 {
        if let Some(pi) = objects[tidx].owner_index
            && pi < projectiles.len()
        {
            let ptag = projectiles[pi].def_tag;
            projectiles[pi].alive = false;
            objects[tidx].dormant_proj_tag = Some(ptag);
        } else {
            objects[tidx].dormant_proj_tag = objects[tidx].active_proj_tag;
        }
        objects[tidx].owner_type = 4;
        objects[tidx].owner_index = None;
        objects[tidx].active_proj_tag = None;
        objects[tidx].flags |= 0x110;
        if let Some(d) = datum_ids.as_deref_mut() {
            d.register_dormant_proj(tidx);
        }
    }
    if (kind & 8) != 0
        && let Some(cur_tag) = objects[tidx].dormant_proj_tag
        && let Some(sec_tag) = data
            .proj_defs
            .get(&cur_tag)
            .and_then(|d| d.tag.secondary_projectile)
    {
        objects[tidx].dormant_proj_tag = Some(sec_tag);
    }
    if (kind & 4) != 0 {
        monsters[mi].ammo_remaining = monsters[mi].ammo_remaining.saturating_add(1);
        crate::setup::delete_object_slot_opt(datum_ids, objects, tidx);
    } else {
        monsters[mi].carried_object = Some(tidx);
        let arti_tag = if objects[tidx].owner_type == 4 {
            objects[tidx]
                .dormant_proj_tag
                .and_then(|ptag| data.proj_defs.get(&ptag))
                .and_then(|pdef| pdef.artifact_tag())
        } else {
            None
        };
        monsters[mi].carried_artifact = arti_tag;
        if let Some(atag) = arti_tag
            && objects[tidx].artifact_charges == -1
            && let Some(arti_def) = data.artifact_defs.get(&atag)
        {
            let extra = if arti_def.random_charges > 0 {
                rng.draw_scaled(SITE_ARTIFACT_CHARGES, i32::from(arti_def.random_charges)) as i8
            } else {
                0
            };
            objects[tidx].artifact_charges = (arti_def.initial_charges as i8).wrapping_add(extra);
        }
        objects[tidx].flags = (objects[tidx].flags & !0x1_0000) | 0x200;
    }
}

pub fn give_monster_object(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    projectiles: &mut [crate::projectiles::M3Projectile],
    mi: usize,
    target_obj_idx: usize,
) -> bool {
    let Some(target_gen) = objects.get(target_obj_idx).map(|o| o.generation) else {
        return false;
    };
    let kind =
        monster_could_pick_up_object(data, objects, monsters, mi, target_obj_idx, target_gen);
    if kind == 0 {
        return false;
    }
    apply_pickup_result(
        data,
        rng,
        objects,
        monsters,
        projectiles,
        mi,
        target_obj_idx,
        kind,
        None,
    );
    true
}

pub(super) fn within_pickup_distance(
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
    tidx: usize,
) -> bool {
    let Some(to) = objects.get(tidx) else {
        return false;
    };
    if (to.flags & 0x10_0000) != 0 {
        return false;
    }
    let mo = &objects[monsters[mi].object_index];
    distance_2d(to.x, to.y, mo.x, mo.y) < 0x101
}

#[allow(clippy::too_many_arguments)]
pub(super) fn monster_picking_up(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    projectiles: &mut [crate::projectiles::M3Projectile],
    mi: usize,
    anim_flags: u32,
    mut map_actions: Option<&mut crate::map_actions::MapActionRuntime>,
) {
    if (anim_flags & 2) != 0
        && let Some(tidx) = monsters[mi].pickup_object
    {
        let tgen = monsters[mi].pickup_object_gen;
        let kind = monster_could_pick_up_object(data, objects, monsters, mi, tidx, tgen);
        if kind != 0 && within_pickup_distance(objects, monsters, mi, tidx) {
            apply_pickup_result(
                data,
                rng,
                objects,
                monsters,
                projectiles,
                mi,
                tidx,
                kind,
                map_actions.as_deref_mut().map(|ma| &mut ma.datum_ids),
            );
            if (monsters[mi].flags & MONS_FLAG_MAP_ACTION_MOVE) != 0 {
                monsters[mi].map_action_waypoint_reached = true;
                if let Some(action_idx) = monsters[mi].map_action_index
                    && let Some(ma) = map_actions
                {
                    ma.set_action_success(action_idx, tick as i32, rng);
                }
            }
        }
    }
    if (anim_flags & 4) != 0 {
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn monster_activating_object(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    anim_flags: u32,
    activate: bool,
    map_actions: Option<&mut crate::map_actions::MapActionRuntime>,
) {
    if (anim_flags & 2) != 0
        && let Some(tidx) = monsters[mi].pickup_object
        && tidx < objects.len()
        && objects[tidx].generation == monsters[mi].pickup_object_gen
        && monster_can_activate_object(objects, tidx, activate)
    {
        if activate {
            objects[tidx].activation_flags |= 0x20;
        } else {
            objects[tidx].activation_flags &= !0x20;
        }
        if (monsters[mi].flags & MONS_FLAG_MAP_ACTION_MOVE) != 0 {
            monsters[mi].map_action_waypoint_reached = true;
            if let Some(action_idx) = monsters[mi].map_action_index
                && let Some(ma) = map_actions
            {
                ma.set_action_success(action_idx, tick as i32, rng);
            }
        }
    }
    if (anim_flags & 4) != 0 {
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
    }
}

pub fn monster_is_at_destination(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    monster_is_at_destination_with_ma(0, data, rng, objects, monsters, mi, None);
}

pub(super) fn monster_is_at_destination_with_ma(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    map_actions: Option<&mut crate::map_actions::MapActionRuntime>,
) {
    monsters[mi].flags &= !0x0002_0000;
    if (monsters[mi].flags & MONS_FLAG_PICKUP_GOAL) != 0 {
        monsters[mi].flags &= !MONS_FLAG_PICKUP_GOAL;
        if let Some(tidx) = monsters[mi].pickup_object {
            let tgen = monsters[mi].pickup_object_gen;
            if monster_could_pick_up_object(data, objects, monsters, mi, tidx, tgen) != 0
                && within_pickup_distance(objects, monsters, mi, tidx)
            {
                set_monster_action(data, rng, objects, monsters, mi, ACTION_PICKING_UP, 0);
                return;
            }
        }
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
        return;
    }
    let act_flags = monsters[mi].flags2 & 0x30000;
    if act_flags != 0 {
        monsters[mi].flags2 &= !0x30000;
        let activate = (act_flags & 0x10000) != 0;
        if monsters[mi].pickup_object.is_some_and(|tidx| {
            tidx < objects.len() && monster_can_activate_object(objects, tidx, activate)
        }) {
            let action = if activate {
                ACTION_FALLING_11
            } else {
                ACTION_FALLING_12
            };
            set_monster_action(data, rng, objects, monsters, mi, action, 0);
        } else {
            set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
        }
        return;
    }
    advance_monster_waypoint_with_ma(tick, data, rng, objects, monsters, mi, map_actions);
}

pub fn make_monster_taunt(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    if matches!(
        monsters[mi].action,
        ACTION_DYING | ACTION_DEAD | ACTION_ACTION_15 | ACTION_ACTION_16
    ) {
        return;
    }
    let reps = (((i32::from(rng.draw(SITE_MONSTER_TAUNT_REPS)) << 2) >> 16) + 1) as u8;
    set_monster_action(data, rng, objects, monsters, mi, ACTION_TAUNTING, reps);
}

pub fn make_monster_celebrate(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    if matches!(
        monsters[mi].action,
        ACTION_DYING | ACTION_DEAD | ACTION_ACTION_15 | ACTION_ACTION_16
    ) {
        return;
    }
    let timer = (rng.draw_scaled(SITE_MONSTER_WIN_CELEBRATE, 20) + 30) as u8;
    set_monster_action(data, rng, objects, monsters, mi, ACTION_CELEBRATING, timer);
}

pub fn monster_taunting(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    let obj_idx = monsters[mi].object_index;
    if (objects[obj_idx].flags & 4) == 0 {
        return;
    }
    let next = (monsters[mi].sub_action as i8).wrapping_sub(1);
    monsters[mi].sub_action = next as u8;
    if next <= 0 {
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_internal_prgr(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<crate::projectiles::M3Projectile>,
    monsters: &[M3Monster],
    mi: usize,
    tag: [u8; 4],
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
) {
    spawn_internal_prgr_with_id(
        data,
        rng,
        objects,
        projectiles,
        monsters,
        mi,
        tag,
        sound,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_internal_prgr_with_id(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<crate::projectiles::M3Projectile>,
    monsters: &[M3Monster],
    mi: usize,
    tag: [u8; 4],
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
    datum_ids: Option<&mut crate::setup::DatumIds>,
) {
    let prgr_tag = FourCC(tag);
    if !data.prgr_defs.contains_key(&prgr_tag) {
        return;
    }
    let obj_idx = monsters[mi].object_index;
    let o = &objects[obj_idx];
    let params = crate::projectiles::ProjectileGroupParams {
        flags: 0,
        origin: [o.x, o.y, o.z],
        speed: 0,
        vel: [0, 0, 0],
        owner_monster: Some(mi),
        owner_object: Some(obj_idx),
        visual_owner: None,
    };
    crate::projectiles::spawn_projectile_group_with_params_and_sound_id(
        data,
        rng,
        objects,
        projectiles,
        prgr_tag,
        obj_idx,
        params,
        sound,
        None,
        datum_ids,
    );
}

pub(crate) fn spawn_internal_prgr_ctx(ctx: &mut crate::ctx::M3SimCtx<'_>, mi: usize, tag: [u8; 4]) {
    let prgr_tag = FourCC(tag);
    if !ctx.data.prgr_defs.contains_key(&prgr_tag) {
        return;
    }
    let obj_idx = ctx.monsters[mi].object_index;
    let o = &ctx.objects[obj_idx];
    let params = crate::projectiles::ProjectileGroupParams {
        flags: 0,
        origin: [o.x, o.y, o.z],
        speed: 0,
        vel: [0, 0, 0],
        owner_monster: Some(mi),
        owner_object: Some(obj_idx),
        visual_owner: None,
    };
    crate::projectiles::spawn_projectile_group_ctx(ctx, prgr_tag, obj_idx, params);
}

pub fn monster_paralyzed(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    let obj_idx = monsters[mi].object_index;
    let paralysis_mod = objects[obj_idx]
        .object_tag
        .and_then(|id| data.object_defs.get(&id))
        .map_or(0x100i16, |d| d.effect_modifiers[5]);

    if monsters[mi].timer_b2 >= 0 {
        return;
    }

    match monsters[mi].sub_action {
        0x1d => {
            monsters[mi].sub_action = 0x1e;
            let r = i32::from(rng.draw(SITE_MONSTER_PARALYSIS_DURATION));
            let dur = (((r * 210) >> 16) + 150) as i16;
            monsters[mi].timer_b2 = ((i32::from(dur) * i32::from(paralysis_mod)) >> 8) as i16;
        }
        0x1e => {
            monsters[mi].sub_action = 0x1f;
            monsters[mi].timer_b2 = 0x1e;
        }
        0x1f => {
            set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub fn monster_paralyzed_with_projectiles(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    monsters: &mut [M3Monster],
    projectiles: &mut Vec<crate::projectiles::M3Projectile>,
    mi: usize,
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
) {
    monster_paralyzed_with_projectiles_id(
        data,
        rng,
        objects,
        monsters,
        projectiles,
        mi,
        sound,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn monster_paralyzed_with_projectiles_id(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    monsters: &mut [M3Monster],
    projectiles: &mut Vec<crate::projectiles::M3Projectile>,
    mi: usize,
    mut sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
) {
    spawn_internal_prgr_with_id(
        data,
        rng,
        objects,
        projectiles,
        monsters,
        mi,
        *b"inpe",
        sound.as_deref_mut(),
        datum_ids.as_deref_mut(),
    );

    let obj_idx = monsters[mi].object_index;
    let paralysis_mod = objects[obj_idx]
        .object_tag
        .and_then(|id| data.object_defs.get(&id))
        .map_or(0x100i16, |d| d.effect_modifiers[5]);

    if monsters[mi].timer_b2 >= 0 {
        return;
    }

    match monsters[mi].sub_action {
        0x1d => {
            monsters[mi].sub_action = 0x1e;
            let r = i32::from(rng.draw(SITE_MONSTER_PARALYSIS_DURATION));
            let dur = (((r * 210) >> 16) + 150) as i16;
            monsters[mi].timer_b2 = ((i32::from(dur) * i32::from(paralysis_mod)) >> 8) as i16;
        }
        0x1e => {
            spawn_internal_prgr_with_id(
                data,
                rng,
                objects,
                projectiles,
                monsters,
                mi,
                *b"inps",
                sound,
                datum_ids,
            );
            monsters[mi].sub_action = 0x1f;
            monsters[mi].timer_b2 = 0x1e;
        }
        0x1f => {
            set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
        }
        _ => {}
    }
}

pub fn monster_celebrating(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    anim_finished: bool,
) {
    if !anim_finished {
        return;
    }
    let next = (monsters[mi].sub_action as i8).wrapping_sub(1);
    monsters[mi].sub_action = next as u8;
    if next <= 0 {
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
        return;
    }
    let r = rng.draw(SITE_MONSTER_SET_ACTION_CELEBRATE);
    let spd = ((i32::from(r) << 7) >> 16) + 0xc0;
    let obj_idx = monsters[mi].object_index;
    if objects[obj_idx].is_skeletal
        && let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag)
    {
        let state_index = mons_def.i16_at(0x34);
        set_object_skan_animation(data, rng, &mut objects[obj_idx], state_index, spd << 8);
    }
}

pub fn monster_standing(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    let obj_idx = monsters[mi].object_index;
    let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag) else {
        return;
    };
    if objects[obj_idx].is_skeletal {
        monsters[mi].sub_action = 0x20;
        let r = rng.draw(SITE_MONSTER_IDLE_SPEED);
        let speed = (((i32::from(r) << 7) >> 16) + 0xc0) << 8;
        let idle_state = mons_def.i16_at(0x08);
        set_object_skan_animation(data, rng, &mut objects[obj_idx], idle_state, speed);
    }
}
