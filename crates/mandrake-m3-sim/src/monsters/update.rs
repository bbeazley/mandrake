use super::*;

pub(crate) fn update_monsters_ctx(
    ctx: &mut crate::ctx::M3SimCtx<'_>,
    winning_team: Option<i16>,
    mut map_actions: Option<&mut crate::map_actions::MapActionRuntime>,
    fire: Option<&crate::fire::FireState>,
    path_scratch: Option<&mut crate::pathfinding::PathScratch>,
) {
    let tick = ctx.tick;
    let data = ctx.data;
    let rng = &mut *ctx.rng;
    let objects = &mut *ctx.objects;
    let monsters = &mut *ctx.monsters;
    let projectiles = &mut *ctx.projectiles;
    let explosions = &mut ctx.explosions;
    let team_stats = &mut *ctx.team_stats;
    let visual_events = &mut ctx.visual_events;
    let sound = &mut ctx.sound;
    let mesh_effects = &mut ctx.mesh_effects;
    let mut local_scratch = crate::pathfinding::PathScratch::default();
    let path_scratch = path_scratch.unwrap_or(&mut local_scratch);
    if let Some(wt) = winning_team {
        for m in monsters.iter_mut() {
            m.is_winning_team = m.team == wt;
        }
    }
    let count = monsters.len();

    let mut i = (tick & 0x3f) as usize;
    while i < count {
        if monsters[i].identifier != 0
            && monsters[i].alive
            && (monsters[i].flags & MONS_FLAG_INACTIVE) == 0
        {
            let obj_idx = monsters[i].object_index;
            objects[obj_idx].flags &= !0x0200_0000;

            if winning_team == Some(monsters[i].team)
                && data
                    .monster_defs
                    .get(&monsters[i].monster_tag)
                    .is_some_and(|d| d.monster_class() != 5)
                && (monsters[i].flags & 0x0200_0000) == 0
                && matches!(
                    monsters[i].action,
                    ACTION_STANDING | ACTION_TURNING | ACTION_MOVING | ACTION_TURNING_TO_MOVE
                )
            {
                let timer = (rng.draw_scaled(SITE_MONSTER_WIN_CELEBRATE, 20) + 30) as u8;
                set_monster_action(data, rng, objects, monsters, i, ACTION_CELEBRATING, timer);
            }

            let action = monsters[i].action;
            if action == ACTION_MOVING || action == ACTION_TURNING_TO_MOVE {
                if (monsters[i].flags & MONS_FLAG_CHASING) != 0 {
                    let b2 = i32::from(monsters[i].timer_b2);
                    let has_mon_target = (monsters[i].flags & MONS_FLAG_HAS_TARGET) != 0;
                    let target_pos = if has_mon_target
                        && let Some(ti) = monsters[i].target
                        && ti < monsters.len()
                        && monsters[ti].alive
                        && (monsters[ti].flags & MONS_FLAG_INACTIVE) == 0
                    {
                        let to = &objects[monsters[ti].object_index];
                        if b2 > 0 {
                            Some((to.x + i32::from(to.vx) * b2, to.y + i32::from(to.vy) * b2))
                        } else {
                            Some((to.x, to.y))
                        }
                    } else {
                        monsters[i].attack_target_pos.map(|p| (p[0], p[1]))
                    };
                    if let Some((tx, ty)) = target_pos {
                        let ox = objects[obj_idx].x;
                        let oy = objects[obj_idx].y;
                        let dist = distance_2d(ox, oy, tx, ty);
                        if dist < 0x800 {
                            monsters[i].flags |= 0x100;
                        } else {
                            monsters[i].flags &= !0x100;
                        }
                        let mut needs_recalc = false;
                        if (monsters[i].flags & 0x8_0000) != 0 {
                            let retreat_more = if has_mon_target {
                                match monsters[i].target {
                                    Some(ti) if ti < monsters.len() => data
                                        .monster_defs
                                        .get(&monsters[ti].monster_tag)
                                        .is_none_or(|d| dist < i32::from(d.i16_at(0x1f4))),
                                    _ => true,
                                }
                            } else {
                                true
                            };
                            if retreat_more {
                                needs_recalc = true;
                            } else {
                                monsters[i].flags &= !0x10_0000;
                            }
                        } else if let Some(mons_def) =
                            data.monster_defs.get(&monsters[i].monster_tag)
                        {
                            let (dist_unled, dz_unled, dz_led, tgt_r) = if has_mon_target
                                && let Some(ti) = monsters[i].target
                                && ti < monsters.len()
                                && monsters[ti].alive
                                && (monsters[ti].flags & MONS_FLAG_INACTIVE) == 0
                            {
                                let to = &objects[monsters[ti].object_index];
                                let base_tz = to.z - i32::from(to.min_z);
                                let led_tz = if b2 > 0 {
                                    base_tz + i32::from(to.vz) * b2
                                } else {
                                    base_tz
                                };
                                (
                                    distance_2d(ox, oy, to.x, to.y),
                                    objects[obj_idx].z - base_tz,
                                    objects[obj_idx].z - led_tz,
                                    i32::from(to.col_radius),
                                )
                            } else {
                                let tz = monsters[i]
                                    .attack_target_pos
                                    .map_or(objects[obj_idx].z, |p| p[2]);
                                let dz = objects[obj_idx].z - tz;
                                (dist, dz, dz, 0)
                            };
                            let my_r = i32::from(objects[obj_idx].col_radius);
                            let target_monster = has_mon_target
                                .then_some(monsters[i].target)
                                .flatten()
                                .filter(|&ti| ti < monsters.len() && monsters[ti].alive)
                                .map(|ti| &monsters[ti]);
                            let datum_ids_ref = map_actions.as_deref().map(|ma| &ma.datum_ids);
                            let atk = crate::combat::choose_attack_for_path_with_datum_ids(
                                data,
                                mons_def,
                                &monsters[i],
                                target_monster,
                                dist_unled,
                                dz_unled,
                                my_r,
                                tgt_r,
                                datum_ids_ref,
                            );
                            if let Some(atk_idx) = atk {
                                let atk = &mons_def.attacks[atk_idx];
                                let eff_proj = crate::setup::effective_attack_projectile_opt(
                                    datum_ids_ref,
                                    monsters[i].monster_tag,
                                    atk_idx,
                                    atk,
                                );
                                let (min_r, max_r) =
                                    crate::combat::attack_effective_range_with_proj(
                                        data, atk, eff_proj, my_r, tgt_r, dist, dz_led,
                                    );
                                let range_status = if dist < min_r {
                                    dist - min_r
                                } else if dist < max_r
                                    || dist - i32::from(monsters[i].movement_speed) * b2 < min_r
                                {
                                    monsters[i].dest_x = ox;
                                    monsters[i].dest_y = oy;
                                    0
                                } else {
                                    dist - max_r
                                };
                                if range_status != 0 {
                                    needs_recalc = true;
                                }
                            }
                        }
                        if needs_recalc {
                            monsters[i].flags |= MONS_FLAG_RECALC_PATH;
                        }
                    }
                } else if (monsters[i].flags & MONS_FLAG_PICKUP_GOAL) != 0
                    || (monsters[i].flags2 & 0x30000) != 0
                {
                    monsters[i].flags |= MONS_FLAG_RECALC_PATH;
                } else if !monsters[i].has_path {
                    let ox = objects[obj_idx].x;
                    let oy = objects[obj_idx].y;
                    monsters[i].dest_x = ox;
                    monsters[i].dest_y = oy;
                    monsters[i].dist_to_dest = 0;
                    monsters[i].desired_facing = arctangent(0, 0);
                } else {
                    let cur_dest = (monsters[i].path_dest_x, monsters[i].path_dest_y);
                    let object_grid = map_actions.as_deref().map(|ma| &ma.datum_ids.object_grid);
                    let ((px, py), at_dest) =
                        crate::pathfinding::adjust_destination_for_obstacles_with_grid(
                            data,
                            objects,
                            monsters,
                            i,
                            cur_dest,
                            object_grid,
                        );
                    monsters[i].dest_x = px;
                    monsters[i].dest_y = py;
                    let ox = objects[obj_idx].x;
                    let oy = objects[obj_idx].y;
                    match at_dest {
                        crate::pathfinding::AtDestChange::Clear => {
                            monsters[i].flags &= !MONS_FLAG_AT_DEST;
                        }
                        crate::pathfinding::AtDestChange::Set => {
                            monsters[i].flags |= MONS_FLAG_AT_DEST;
                        }
                        crate::pathfinding::AtDestChange::Keep => {}
                    }
                    let dx = px - ox;
                    let dy = py - oy;
                    monsters[i].dist_to_dest =
                        distance_2d(ox, oy, px, py).min(i32::from(i16::MAX)) as i16;
                    monsters[i].desired_facing = arctangent(dx, dy);
                }
            }
        }
        i += 0x40;
    }

    crate::combat::update_auto_targeting(tick, data, objects, monsters);

    for mi in 0..count {
        if monsters[mi].identifier == 0
            || !monsters[mi].alive
            || (monsters[mi].flags & MONS_FLAG_INACTIVE) != 0
        {
            continue;
        }

        if monsters[mi].target.is_none() {
            monsters[mi].flags &= !MONS_FLAG_HAS_TARGET;
        }
        if monsters[mi].field_df > 0 {
            monsters[mi].field_df -= 1;
        }

        let obj_idx = monsters[mi].object_index;
        let mut proj_events = Vec::new();
        let anim_flags = animate_object_with_events_and_sound(
            data,
            rng,
            &mut objects[obj_idx],
            &mut proj_events,
            sound.as_mut(),
        );
        for ev in proj_events {
            let facing = objects[obj_idx].facing;
            let my_team = monsters[mi].team;
            let mut spawn_pos = ev.pos;
            let mut auto_target_monster: Option<usize> = None;
            let mut auto_target_obj: Option<usize> = None;
            if let Some(pdef) = data.proj_defs.get(&ev.proj_tag) {
                if (pdef.tag.flags & crate::data::PROJ_FLAG_AUTO_TARGET) != 0 {
                    let Some((tmi, toi)) = crate::projectiles::find_auto_target_monster(
                        data,
                        objects,
                        map_actions.as_deref().map(|ma| &ma.datum_ids.object_grid),
                        spawn_pos,
                        pdef.i16_at(0x8c),
                    ) else {
                        continue;
                    };
                    auto_target_monster = Some(tmi);
                    auto_target_obj = Some(toi);
                }
                if (pdef.tag.flags & crate::data::PROJ_FLAG_SNAP_TO_TARGET) != 0
                    && let Some(toi) = auto_target_obj
                {
                    let to = &objects[toi];
                    spawn_pos = [
                        to.x,
                        to.y,
                        to.z + ((i32::from(to.min_z) + i32::from(to.max_z)) >> 1),
                    ];
                }
            }
            if let Some(pidx) = crate::projectiles::spawn_projectile_with_id(
                data,
                rng,
                objects,
                projectiles,
                ev.proj_tag,
                crate::projectiles::ProjectileSpawn {
                    x: spawn_pos[0],
                    y: spawn_pos[1],
                    z: spawn_pos[2],
                    facing,
                    vx: 0,
                    vy: 0,
                    vz: 0,
                },
                sound.as_mut(),
                map_actions.as_deref_mut().map(|ma| &mut ma.datum_ids),
            ) {
                let p_obj = projectiles[pidx].object_index;
                objects[p_obj].owner_object = Some(obj_idx);
                projectiles[pidx].owner_monster = Some(mi);
                projectiles[pidx].owner_team = my_team;
                projectiles[pidx].target_monster = auto_target_monster;
                if let Some(proj_def) = data.proj_defs.get(&ev.proj_tag) {
                    if (proj_def.tag.flags & crate::data::PROJ_FLAG_MARK_TARGET) != 0
                        && let Some(toi) = auto_target_obj
                    {
                        objects[toi].flags |= 0x0200_0000;
                    }
                    if (proj_def.tag.flags & crate::data::PROJ_FLAG_LIGHTNING) != 0 {
                        let ok = if let Some(toi) = auto_target_obj {
                            let to = &objects[toi];
                            let dest = [
                                to.x,
                                to.y,
                                to.z + ((i32::from(to.min_z) + i32::from(to.max_z)) >> 1),
                            ];
                            crate::projectiles::init_projectile_lightning(
                                data,
                                rng,
                                objects,
                                projectiles,
                                pidx,
                                Some(obj_idx),
                                Some(toi),
                                dest,
                            )
                        } else {
                            false
                        };
                        if !ok {
                            projectiles[pidx].alive = false;
                            crate::projectiles::free_projectile_object(
                                map_actions.as_deref_mut().map(|ma| &mut ma.datum_ids),
                                objects,
                                p_obj,
                            );
                            continue;
                        }
                    }
                    if (proj_def.tag.flags
                        & (crate::data::PROJ_FLAG_DETONATES_AT_CREATION
                            | crate::data::PROJ_FLAG_DETONATES_WITHOUT_TARGET))
                        != 0
                    {
                        crate::projectiles::emit_immediate_proj_lpgr(
                            tick,
                            data,
                            objects,
                            monsters,
                            projectiles,
                            pidx,
                            visual_events.as_deref_mut(),
                        );
                        let hit_monster = projectiles[pidx].target_monster;
                        let hit_object =
                            hit_monster.and_then(|tmi| monsters.get(tmi).map(|m| m.object_index));
                        if (proj_def.tag.flags & crate::data::PROJ_FLAG_DETONATES_WITHOUT_TARGET)
                            != 0
                            || hit_monster.is_some()
                        {
                            let mut dctx = crate::ctx::M3SimCtx {
                                tick,
                                data,
                                rng,
                                objects,
                                monsters,
                                projectiles,
                                explosions: explosions.as_deref_mut(),
                                team_stats,
                                visual_events: visual_events.as_deref_mut(),
                                sound: sound.as_mut().map(|s| crate::snapshot::M3SoundSink {
                                    tick: s.tick,
                                    events: s.events,
                                }),
                                mesh_effects: mesh_effects.as_deref_mut(),
                                datum_ids: map_actions.as_deref_mut().map(|ma| &mut ma.datum_ids),
                                fire: None,
                                scenery_grid: None,
                            };
                            crate::projectiles::detonate_projectile_ctx(
                                &mut dctx,
                                pidx,
                                0,
                                crate::projectiles::DetonationOpts {
                                    hit_monster,
                                    hit_object,
                                    ..crate::projectiles::DetonationOpts::default()
                                },
                            );
                        }
                        if projectiles[pidx].alive {
                            projectiles[pidx].alive = false;
                            crate::projectiles::free_projectile_object(
                                map_actions.as_deref_mut().map(|ma| &mut ma.datum_ids),
                                objects,
                                p_obj,
                            );
                        }
                    }
                }
            }
        }
        let anim_finished = (anim_flags & 4) != 0;

        let action = monsters[mi].action;
        if !(ACTION_ATTACKING..=ACTION_ACTION_17).contains(&action) {
            if (monsters[mi].flags & MONS_FLAG_RECALC_PATH) != 0 {
                recalculate_monster_path(
                    tick,
                    data,
                    rng,
                    objects,
                    monsters,
                    mi,
                    map_actions.as_deref_mut(),
                    fire,
                    path_scratch,
                );
            }
            if (monsters[mi].flags & MONS_FLAG_STOP) != 0 {
                let had_800000 = (monsters[mi].flags & 0x0080_0000) != 0;
                set_monster_action(data, rng, objects, monsters, mi, ACTION_STANDING, 0);
                if had_800000 {
                    monsters[mi].flags |= 0x0080_0000;
                    crate::combat::monster_special_ability(data, rng, objects, monsters, mi);
                }
                monsters[mi].flags &= !0x1040;
                monsters[mi].waypoint_count = 0;
            }
        }

        let cur_action = monsters[mi].action;
        let dec_b2 = matches!(
            cur_action,
            ACTION_STANDING
                | ACTION_CELEBRATING
                | ACTION_TAUNTING
                | ACTION_MOVING
                | ACTION_TURNING
                | ACTION_TURNING_TO_MOVE
                | ACTION_FLINCHING
                | ACTION_DYING..=ACTION_ACTION_17
        );
        if dec_b2 && monsters[mi].timer_b2 >= 0 {
            monsters[mi].timer_b2 -= 1;
        }

        if (monsters[mi].flags2 & 0x100) != 0 {
            let next_timer = monsters[mi].confusion_timer.wrapping_sub(1);
            monsters[mi].confusion_timer = next_timer;
            if next_timer < 1 {
                monsters[mi].flags &= !0x1000_0000;
                monsters[mi].flags2 &= !0x108;
                set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
            } else if monsters[mi].action == ACTION_STANDING {
                monster_confused(
                    data,
                    rng,
                    objects,
                    monsters,
                    mi,
                    map_actions.as_deref().map(|ma| &ma.datum_ids),
                );
            }
        }

        let dispatch_action = monsters[mi].action;
        let handled_by_combat = {
            let mut cctx = crate::ctx::M3SimCtx {
                tick,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                explosions: explosions.as_deref_mut(),
                team_stats,
                visual_events: visual_events.as_deref_mut(),
                sound: sound.as_mut().map(|s| crate::snapshot::M3SoundSink {
                    tick: s.tick,
                    events: s.events,
                }),
                mesh_effects: mesh_effects.as_deref_mut(),
                datum_ids: map_actions.as_deref_mut().map(|ma| &mut ma.datum_ids),
                fire: None,
                scenery_grid: None,
            };
            crate::combat::update_monster_combat_tick_ctx(&mut cctx, mi)
        };

        if !handled_by_combat {
            match dispatch_action {
                ACTION_STANDING => {
                    monster_standing(data, rng, objects, monsters, mi);
                }
                ACTION_CELEBRATING => {
                    monster_celebrating(data, rng, objects, monsters, mi, anim_finished);
                }
                ACTION_TAUNTING => {
                    monster_taunting(data, rng, objects, monsters, mi);
                }
                ACTION_MOVING
                | ACTION_TURNING
                | ACTION_TURNING_TO_MOVE
                | ACTION_TURNING_TO_ATTACK => {
                    monster_moving_with_datum_ids(
                        data,
                        rng,
                        objects,
                        monsters,
                        mi,
                        map_actions.as_deref_mut().map(|ma| &mut ma.datum_ids),
                    );
                }
                ACTION_PICKING_UP => {
                    monster_picking_up(
                        tick,
                        data,
                        rng,
                        objects,
                        monsters,
                        projectiles,
                        mi,
                        anim_flags,
                        map_actions.as_deref_mut(),
                    );
                }
                ACTION_FALLING_11 => {
                    monster_activating_object(
                        tick,
                        data,
                        rng,
                        objects,
                        monsters,
                        mi,
                        anim_flags,
                        true,
                        map_actions.as_deref_mut(),
                    );
                }
                ACTION_FALLING_12 => {
                    monster_activating_object(
                        tick,
                        data,
                        rng,
                        objects,
                        monsters,
                        mi,
                        anim_flags,
                        false,
                        map_actions.as_deref_mut(),
                    );
                }
                ACTION_ACTION_16 => {
                    monster_paralyzed_with_projectiles_id(
                        data,
                        rng,
                        objects,
                        monsters,
                        projectiles,
                        mi,
                        sound.as_mut(),
                        map_actions.as_deref_mut().map(|ma| &mut ma.datum_ids),
                    );
                }
                _ => {}
            }
        }

        if let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag) {
            let max_mana = mons_def.i16_at(0x214);
            if max_mana != 0 && monsters[mi].mana < max_mana {
                let regen = mons_def.i16_at(0x216);
                monsters[mi].mana = monsters[mi].mana.saturating_add(regen).min(max_mana);
            }
        }
    }
}

pub fn update_monsters(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
) {
    let count = monsters.len();

    let mut i = (tick & 0x3f) as usize;
    while i < count {
        if monsters[i].identifier != 0
            && monsters[i].alive
            && (monsters[i].flags & MONS_FLAG_INACTIVE) == 0
        {
            let obj_idx = monsters[i].object_index;
            objects[obj_idx].flags &= !0x0200_0000;

            let action = monsters[i].action;
            if action == ACTION_MOVING || action == ACTION_TURNING_TO_MOVE {
                if (monsters[i].flags & MONS_FLAG_CHASING) != 0 {
                    let b2 = i32::from(monsters[i].timer_b2);
                    let has_mon_target = (monsters[i].flags & MONS_FLAG_HAS_TARGET) != 0;
                    let target_pos = if has_mon_target
                        && let Some(ti) = monsters[i].target
                        && ti < monsters.len()
                        && monsters[ti].alive
                        && (monsters[ti].flags & MONS_FLAG_INACTIVE) == 0
                    {
                        let to = &objects[monsters[ti].object_index];
                        if b2 > 0 {
                            Some((to.x + i32::from(to.vx) * b2, to.y + i32::from(to.vy) * b2))
                        } else {
                            Some((to.x, to.y))
                        }
                    } else {
                        monsters[i].attack_target_pos.map(|p| (p[0], p[1]))
                    };
                    if let Some((tx, ty)) = target_pos {
                        let ox = objects[obj_idx].x;
                        let oy = objects[obj_idx].y;
                        let dist = distance_2d(ox, oy, tx, ty);
                        if dist < 0x800 {
                            monsters[i].flags |= 0x100;
                        } else {
                            monsters[i].flags &= !0x100;
                        }
                        let mut needs_recalc = false;
                        if (monsters[i].flags & 0x8_0000) != 0 {
                            let retreat_more = if has_mon_target {
                                match monsters[i].target {
                                    Some(ti) if ti < monsters.len() => data
                                        .monster_defs
                                        .get(&monsters[ti].monster_tag)
                                        .is_none_or(|d| dist < i32::from(d.i16_at(0x1f4))),
                                    _ => true,
                                }
                            } else {
                                true
                            };
                            if retreat_more {
                                needs_recalc = true;
                            } else {
                                monsters[i].flags &= !0x10_0000;
                            }
                        } else if let Some(mons_def) =
                            data.monster_defs.get(&monsters[i].monster_tag)
                        {
                            let (dist_unled, dz_unled, dz_led, tgt_r) = if has_mon_target
                                && let Some(ti) = monsters[i].target
                                && ti < monsters.len()
                                && monsters[ti].alive
                                && (monsters[ti].flags & MONS_FLAG_INACTIVE) == 0
                            {
                                let to = &objects[monsters[ti].object_index];
                                let base_tz = to.z - i32::from(to.min_z);
                                let led_tz = if b2 > 0 {
                                    base_tz + i32::from(to.vz) * b2
                                } else {
                                    base_tz
                                };
                                (
                                    distance_2d(ox, oy, to.x, to.y),
                                    objects[obj_idx].z - base_tz,
                                    objects[obj_idx].z - led_tz,
                                    i32::from(to.col_radius),
                                )
                            } else {
                                let tz = monsters[i]
                                    .attack_target_pos
                                    .map_or(objects[obj_idx].z, |p| p[2]);
                                let dz = objects[obj_idx].z - tz;
                                (dist, dz, dz, 0)
                            };
                            let my_r = i32::from(objects[obj_idx].col_radius);
                            let target_monster = has_mon_target
                                .then_some(monsters[i].target)
                                .flatten()
                                .filter(|&ti| ti < monsters.len() && monsters[ti].alive)
                                .map(|ti| &monsters[ti]);
                            let atk = crate::combat::choose_attack_for_path(
                                data,
                                mons_def,
                                &monsters[i],
                                target_monster,
                                dist_unled,
                                dz_unled,
                                my_r,
                                tgt_r,
                            );
                            if let Some(atk_idx) = atk {
                                let atk = &mons_def.attacks[atk_idx];
                                let eff_proj = atk.projectile;
                                let (min_r, max_r) =
                                    crate::combat::attack_effective_range_with_proj(
                                        data, atk, eff_proj, my_r, tgt_r, dist, dz_led,
                                    );
                                let range_status = if dist < min_r {
                                    dist - min_r
                                } else if dist < max_r
                                    || dist - i32::from(monsters[i].movement_speed) * b2 < min_r
                                {
                                    monsters[i].dest_x = ox;
                                    monsters[i].dest_y = oy;
                                    0
                                } else {
                                    dist - max_r
                                };
                                if range_status != 0 {
                                    needs_recalc = true;
                                }
                            }
                        }
                        if needs_recalc {
                            monsters[i].flags |= MONS_FLAG_RECALC_PATH;
                        }
                    }
                } else if (monsters[i].flags & MONS_FLAG_PICKUP_GOAL) != 0
                    || (monsters[i].flags2 & 0x30000) != 0
                {
                    monsters[i].flags |= MONS_FLAG_RECALC_PATH;
                } else if !monsters[i].has_path {
                    let ox = objects[obj_idx].x;
                    let oy = objects[obj_idx].y;
                    monsters[i].dest_x = ox;
                    monsters[i].dest_y = oy;
                    monsters[i].dist_to_dest = 0;
                    monsters[i].desired_facing = arctangent(0, 0);
                } else {
                    let cur_dest = (monsters[i].path_dest_x, monsters[i].path_dest_y);
                    let ((px, py), at_dest) = crate::pathfinding::adjust_destination_for_obstacles(
                        data, objects, monsters, i, cur_dest,
                    );
                    monsters[i].dest_x = px;
                    monsters[i].dest_y = py;
                    let ox = objects[obj_idx].x;
                    let oy = objects[obj_idx].y;
                    match at_dest {
                        crate::pathfinding::AtDestChange::Clear => {
                            monsters[i].flags &= !MONS_FLAG_AT_DEST;
                        }
                        crate::pathfinding::AtDestChange::Set => {
                            monsters[i].flags |= MONS_FLAG_AT_DEST;
                        }
                        crate::pathfinding::AtDestChange::Keep => {}
                    }
                    let dx = px - ox;
                    let dy = py - oy;
                    monsters[i].dist_to_dest =
                        distance_2d(ox, oy, px, py).min(i32::from(i16::MAX)) as i16;
                    monsters[i].desired_facing = arctangent(dx, dy);
                }
            }
        }
        i += 0x40;
    }

    for mi in 0..count {
        if monsters[mi].identifier == 0
            || !monsters[mi].alive
            || (monsters[mi].flags & MONS_FLAG_INACTIVE) != 0
        {
            continue;
        }

        if monsters[mi].target.is_none() {
            monsters[mi].flags &= !MONS_FLAG_HAS_TARGET;
        }
        if monsters[mi].field_df > 0 {
            monsters[mi].field_df -= 1;
        }

        let obj_idx = monsters[mi].object_index;
        let anim_flags = animate_object(data, rng, &mut objects[obj_idx]);
        let anim_finished = (anim_flags & 4) != 0;

        let action = monsters[mi].action;
        if !(ACTION_ATTACKING..=ACTION_ACTION_17).contains(&action) {
            if (monsters[mi].flags & MONS_FLAG_RECALC_PATH) != 0 {
                recalculate_monster_path(
                    tick,
                    data,
                    rng,
                    objects,
                    monsters,
                    mi,
                    None,
                    None,
                    &mut crate::pathfinding::PathScratch::default(),
                );
            }
            if (monsters[mi].flags & MONS_FLAG_STOP) != 0 {
                let had_800000 = (monsters[mi].flags & 0x0080_0000) != 0;
                set_monster_action(data, rng, objects, monsters, mi, ACTION_STANDING, 0);
                if had_800000 {
                    monsters[mi].flags |= 0x0080_0000;
                    crate::combat::monster_special_ability(data, rng, objects, monsters, mi);
                }
                monsters[mi].flags &= !0x1040;
                monsters[mi].waypoint_count = 0;
            }
        }

        let cur_action = monsters[mi].action;
        let dec_b2 = matches!(
            cur_action,
            ACTION_STANDING
                | ACTION_CELEBRATING
                | ACTION_TAUNTING
                | ACTION_MOVING
                | ACTION_TURNING
                | ACTION_TURNING_TO_MOVE
                | ACTION_FLINCHING
                | ACTION_DYING..=ACTION_ACTION_17
        );
        if dec_b2 && monsters[mi].timer_b2 >= 0 {
            monsters[mi].timer_b2 -= 1;
        }

        match cur_action {
            ACTION_STANDING => {
                monster_standing(data, rng, objects, monsters, mi);
            }
            ACTION_CELEBRATING => {
                monster_celebrating(data, rng, objects, monsters, mi, anim_finished);
            }
            ACTION_TAUNTING => {
                monster_taunting(data, rng, objects, monsters, mi);
            }
            ACTION_MOVING | ACTION_TURNING | ACTION_TURNING_TO_MOVE | ACTION_TURNING_TO_ATTACK => {
                monster_moving(data, rng, objects, monsters, mi);
            }
            ACTION_ACTION_16 => {
                monster_paralyzed(data, rng, objects, monsters, mi);
            }
            _ => {}
        }

        if let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag) {
            let max_mana = mons_def.i16_at(0x214);
            if max_mana != 0 && monsters[mi].mana < max_mana {
                let regen = mons_def.i16_at(0x216);
                monsters[mi].mana = monsters[mi].mana.saturating_add(regen).min(max_mana);
            }
        }
    }
}
