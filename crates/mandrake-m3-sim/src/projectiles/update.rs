use super::*;

pub fn update_projectiles(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
) {
    let mut dummy_stats = HashMap::new();
    let mut ctx = M3SimCtx::minimal(
        tick,
        data,
        rng,
        objects,
        &mut [],
        projectiles,
        &mut dummy_stats,
    );
    update_projectiles_ctx(&mut ctx);
}

pub(super) fn guide_projectile(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &[M3Monster],
    projectiles: &mut [M3Projectile],
    proj_idx: usize,
) {
    let Some(tmi) = projectiles[proj_idx].target_monster else {
        return;
    };
    if tmi >= monsters.len() || !monsters[tmi].alive {
        return;
    }
    let Some(def) = data.proj_defs.get(&projectiles[proj_idx].def_tag) else {
        return;
    };
    let obj_idx = projectiles[proj_idx].object_index;
    let tgt_obj_idx = monsters[tmi].object_index;
    let cur_angle = crate::physics::m3_arctangent(
        i32::from(objects[obj_idx].vx),
        i32::from(objects[obj_idx].vy),
    );
    let tgt_angle = crate::physics::m3_arctangent(
        objects[tgt_obj_idx].x.wrapping_sub(objects[obj_idx].x),
        objects[tgt_obj_idx].y.wrapping_sub(objects[obj_idx].y),
    );
    let diff = crate::monsters::angle_delta(cur_angle, tgt_angle);
    if diff != 0 {
        let max_turn = i32::from((def.i16_at(0x5a).wrapping_mul(8)) as u16);
        let new_angle = if diff.abs() > max_turn {
            if diff > 0 {
                cur_angle.wrapping_add(max_turn as u16)
            } else {
                cur_angle.wrapping_sub(max_turn as u16)
            }
        } else {
            tgt_angle
        };
        let tidx = (usize::from(new_angle.wrapping_add(0x20)) >> 6) & 0x3ff;
        let t = trig_tables();
        let speed = projectiles[proj_idx].guided_speed;
        objects[obj_idx].vx = ((i32::from(t.cosine[tidx]) * speed) >> 14) as i16;
        objects[obj_idx].vy = ((i32::from(t.sine[tidx]) * speed) >> 14) as i16;
    }
}

pub(super) fn advance_dormant_one_shot_animations(
    data: &M3Data,
    objects: &mut [M3Object],
    dormant: &[M3DormantProjectile],
) {
    for d in dormant {
        let Some(obj) = objects.get_mut(d.object_index) else {
            continue;
        };
        if obj.owner_type != 4 || obj.dormant_proj_tag != Some(d.def_tag) || obj.current_state >= 0
        {
            continue;
        }
        let Some(cur_anim_idx) = obj.current_anim else {
            continue;
        };
        let Some(skan_id) = obj
            .skmd_tag
            .and_then(|id| data.skmd_defs.get(&id))
            .and_then(|s| s.skan_tag)
        else {
            continue;
        };
        let Some(skan) = data.skan_defs.get(&skan_id) else {
            continue;
        };
        let Some(anim) = skan.animations.get(usize::from(cur_anim_idx)) else {
            continue;
        };
        if (anim.flags & 0xa) != 0 {
            continue;
        }
        let fps = data
            .skan_meta
            .get(&skan_id)
            .and_then(|m| m.anim_fps.get(usize::from(cur_anim_idx)).copied())
            .unwrap_or(0);
        let prod = i32::from(fps).wrapping_mul(obj.anim_speed);
        let step = (prod / 30) >> 8;
        if step <= 0 {
            continue;
        }
        let mut accum = obj.anim_accum.wrapping_add(step);
        let mut finished = false;
        loop {
            if obj.current_frame < 0 {
                obj.current_frame = 0;
            }
            if i32::from(obj.current_frame) >= i32::from(anim.frame_count) {
                obj.prev_anim = Some(cur_anim_idx);
                obj.prev_frame = anim.frame_count.saturating_sub(1) as i16;
                obj.blend_weight = 1.0;
                obj.current_anim = None;
                obj.current_frame = -1;
                obj.anim_accum = 0;
                obj.anim_finished = true;
                finished = true;
                break;
            }
            if accum < 0x10000 {
                break;
            }
            accum -= 0x10000;
            obj.current_frame = obj.current_frame.wrapping_add(1);
        }
        if !finished {
            obj.anim_accum = accum;
            if obj.blend_weight > 0.0 && obj.blend_duration > 0.0 {
                obj.blend_weight =
                    (obj.blend_weight + (-1.0f32 / 30.0f32) / obj.blend_duration).max(0.0);
            }
        }
    }
}

pub(super) fn resolve_death_state_index(
    data: &M3Data,
    obj: &M3Object,
    mons: &crate::data::MonsterDef,
    death_slot: usize,
) -> Option<i16> {
    let state_idx = *mons.anim_states.get(death_slot)?;
    let Some(skan_id) = obj
        .skmd_tag
        .and_then(|id| data.skmd_defs.get(&id))
        .and_then(|s| s.skan_tag)
    else {
        return Some(state_idx);
    };
    let (Some(skan), Some(meta)) = (data.skan_defs.get(&skan_id), data.skan_meta.get(&skan_id))
    else {
        return Some(state_idx);
    };
    let is_valid_oneshot = |st: i16| -> bool {
        let Ok(idx) = usize::try_from(st) else {
            return false;
        };
        skan.states.get(idx).is_some_and(|s| s.total_weight > 0)
            && meta
                .state_flags
                .get(idx)
                .is_some_and(|&flags| (flags & 0x1) != 0)
    };
    if is_valid_oneshot(state_idx) {
        return Some(state_idx);
    }
    for fallback_slot in [0x11usize, 0x10, 0x0f, 0x0e] {
        if let Some(&fallback_st) = mons.anim_states.get(fallback_slot)
            && is_valid_oneshot(fallback_st)
        {
            return Some(fallback_st);
        }
    }
    Some(state_idx)
}

pub(crate) fn update_projectiles_ctx(ctx: &mut M3SimCtx<'_>) {
    update_lightning_projectiles(ctx);
    if let Some(events) = ctx.visual_events.as_deref() {
        advance_dormant_one_shot_animations(ctx.data, ctx.objects, &events.dormant_projectiles);
    }

    let mut idx = 0usize;
    while idx < ctx.projectiles.len() {
        if !ctx.projectiles[idx].alive {
            idx += 1;
            continue;
        }

        let obj_idx = ctx.projectiles[idx].object_index;
        if ctx.objects[obj_idx].fade_counter >= 0 {
            animate_and_process_skan_events(ctx, obj_idx);
            let old = ctx.objects[obj_idx].fade_counter;
            ctx.objects[obj_idx].fade_counter = old.wrapping_add(1);
            if old > 0x28 {
                ctx.projectiles[idx].alive = false;
                free_projectile_object(ctx.datum_ids.as_deref_mut(), ctx.objects, obj_idx);
            }
            idx += 1;
            continue;
        }

        if ctx.projectiles[idx].delay != 0 {
            ctx.projectiles[idx].delay = ctx.projectiles[idx].delay.wrapping_sub(1);
            if ctx.projectiles[idx].delay != 0 {
                idx += 1;
                continue;
            }
            if (ctx.objects[obj_idx].flags & 1) == 0 {
                ctx.objects[obj_idx].flags &= !OBJ_FLAG_INACTIVE;
            }
        }

        let def_tag = ctx.projectiles[idx].def_tag;
        let Some(def) = ctx.data.proj_defs.get(&def_tag) else {
            idx += 1;
            continue;
        };
        let def_flags = def.tag.flags;

        let weather_tick = ((idx as u32).wrapping_add(ctx.tick) & 0x1f) == 0;
        let mut action: u32 = 0;

        if (ctx.tick & 7) == 7
            && (ctx.objects[obj_idx].flags & OBJ_FLAG_AT_REST) == 0
            && (def_flags & crate::data::PROJ_FLAG_GUIDED) != 0
            && ctx.projectiles[idx].target_monster.is_some()
        {
            guide_projectile(ctx.data, ctx.objects, ctx.monsters, ctx.projectiles, idx);
        }

        if (ctx.objects[obj_idx].flags & OBJ_FLAG_AT_REST) == 0 || (def_flags & 0x98) != 0 {
            animate_and_process_skan_events(ctx, obj_idx);
            let oflags = ctx.objects[obj_idx].flags;
            if ((oflags & 0x4) != 0 && (def_flags & 0x8) != 0)
                || ((oflags & 0x8) != 0 && (def_flags & 0x10) != 0)
            {
                ctx.projectiles[idx].flags &= !0x2;
                action = 1;
            }
        }

        if def.tag.contrail_or_sprite_tag.is_some()
            && (ctx.objects[obj_idx].flags & OBJ_FLAG_SUBMERGED) == 0
            && ctx.projectiles[idx].contrail_count < def.i16_at(0x1a)
        {
            let old_ticks = ctx.projectiles[idx].contrail_ticks;
            ctx.projectiles[idx].contrail_ticks = old_ticks.wrapping_add(1);
            if old_ticks > def.i16_at(0x18)
                && ctx.rng.draw(SITE_PROJ_CONTRAIL) <= ctx.projectiles[idx].contrail_fraction
            {
                ctx.projectiles[idx].contrail_count =
                    ctx.projectiles[idx].contrail_count.wrapping_add(1);
                ctx.projectiles[idx].contrail_ticks = 0;
                if (def_flags & crate::data::PROJ_FLAG_SPRITE_CONTRAIL) == 0 {
                    if let Some(mut contrail_tag) = def.tag.contrail_or_sprite_tag {
                        let pflags = ctx.projectiles[idx].flags;
                        if (pflags & 0x4) != 0 {
                            contrail_tag = FourCC(*b"indc");
                        }
                        if (pflags & 0x8) != 0 {
                            contrail_tag = FourCC(*b"inst");
                        }
                        let o = &ctx.objects[obj_idx];
                        let orig_pitch = o.pitch;
                        let orig_roll = o.roll;
                        let spawn = ProjectileSpawn {
                            x: o.x,
                            y: o.y,
                            z: o.z,
                            facing: o.facing,
                            vx: o.vx,
                            vy: o.vy,
                            vz: o.vz,
                        };
                        if let Some(ci) = spawn_projectile_with_id(
                            ctx.data,
                            ctx.rng,
                            ctx.objects,
                            ctx.projectiles,
                            contrail_tag,
                            spawn,
                            None,
                            ctx.datum_ids.as_deref_mut(),
                        ) {
                            let c_obj = ctx.projectiles[ci].object_index;
                            ctx.objects[c_obj].pitch = orig_pitch;
                            ctx.objects[c_obj].roll = orig_roll;
                        }
                    }
                } else if let Some(spri_tag) = def.tag.contrail_or_sprite_tag
                    && let Some(events) = ctx.visual_events.as_deref_mut()
                {
                    let o = &ctx.objects[obj_idx];
                    events.sprite_contrails.push(M3SpriteContrailEvent {
                        tick: ctx.tick,
                        x: o.x,
                        y: o.y,
                        z: o.z,
                        spri_tag,
                        scale: o.scale,
                    });
                }
                let step = def.u16_at(0x58);
                if step != 0 {
                    let cur = ctx.projectiles[idx].contrail_fraction;
                    let target = def.u16_at(0x56);
                    let next = if target < cur {
                        cur.saturating_sub(step).max(target)
                    } else {
                        cur.saturating_add(step).min(target)
                    };
                    ctx.projectiles[idx].contrail_fraction = next;
                }
            }
        }

        let mut move_flags = 0u32;
        let mut hit_monster: Option<usize> = None;
        let mut hit_object: Option<usize> = None;
        if (def_flags & crate::data::PROJ_FLAG_LIGHTNING) != 0 {
            if let Some((cur_tip, dest, bolt_state, target_object, ligh_flags)) =
                ctx.projectiles[idx].lightning.as_ref().map(|bolt| {
                    let lf = ctx
                        .data
                        .ligh_defs
                        .get(&bolt.ligh_tag)
                        .map_or(0, |d| d.flags);
                    (bolt.cur_tip, bolt.dest, bolt.state, bolt.target_object, lf)
                })
            {
                ctx.objects[obj_idx].vx = cur_tip[0].wrapping_sub(ctx.objects[obj_idx].x) as i16;
                ctx.objects[obj_idx].vy = cur_tip[1].wrapping_sub(ctx.objects[obj_idx].y) as i16;
                ctx.objects[obj_idx].vz = cur_tip[2].wrapping_sub(ctx.objects[obj_idx].z) as i16;
                ctx.objects[obj_idx].col_radius = 0x80;
                ctx.objects[obj_idx].max_z = 0x40;
                ctx.objects[obj_idx].min_z = -0x40;
                ctx.objects[obj_idx].flags &= !0x10;
                move_flags = crate::physics::move_object_with_datum_ids(
                    &ctx.data.mesh.mesh,
                    ctx.data.mesh_flags,
                    ctx.data.mesh_ceiling,
                    &ctx.data.object_defs,
                    &ctx.data.skmd_defs,
                    ctx.scenery_grid,
                    ctx.objects,
                    obj_idx,
                    ctx.datum_ids.as_deref_mut(),
                );
                ctx.projectiles[idx].vx = ctx.objects[obj_idx].vx;
                ctx.projectiles[idx].vy = ctx.objects[obj_idx].vy;
                ctx.projectiles[idx].vz = ctx.objects[obj_idx].vz;
                if bolt_state == 1 {
                    ctx.objects[obj_idx].x = dest[0];
                    ctx.objects[obj_idx].y = dest[1];
                    ctx.objects[obj_idx].z = dest[2];
                    if let Some(d) = ctx.datum_ids.as_deref_mut() {
                        d.object_grid.update_object(ctx.objects, obj_idx);
                    }
                    if let Some((toi, tgen)) = target_object
                        && toi < ctx.objects.len()
                        && ctx.objects[toi].owner_type != 0
                        && ctx.objects[toi].generation == tgen
                    {
                        hit_object = Some(toi);
                        if ctx.objects[toi].owner_type == 2 {
                            hit_monster = ctx.objects[toi].owner_index;
                        }
                    }
                    action = 1;
                } else if (move_flags & MOVE_FLAG_OBJECT) != 0 {
                    let other_obj_idx = (move_flags >> 16) as usize;
                    if let Some(other) = ctx.objects.get(other_obj_idx)
                        && other.owner_type == 2
                    {
                        hit_object = Some(other_obj_idx);
                        hit_monster = other.owner_index;
                        ctx.projectiles[idx].target_monster = other.owner_index;
                        if let Some(ref mut bolt) = ctx.projectiles[idx].lightning {
                            bolt.target_object = Some((other_obj_idx, other.generation));
                        }
                        action = 1;
                    }
                } else if (move_flags & 1) != 0 && (ligh_flags & 8) == 0 {
                    if let Some(ref mut bolt) = ctx.projectiles[idx].lightning {
                        bolt.target_object = None;
                        bolt.dest = bolt.cur_tip;
                    }
                    action = 1;
                }
            }
        } else {
            if (ctx.objects[obj_idx].flags & OBJ_FLAG_AT_REST) == 0 {
                if (def_flags & crate::data::PROJ_FLAG_ALIGN_VELOCITY) != 0 {
                    let vx = i32::from(ctx.objects[obj_idx].vx);
                    let vy = i32::from(ctx.objects[obj_idx].vy);
                    let vz = i32::from(ctx.objects[obj_idx].vz);
                    let horiz = crate::physics::isqrt(
                        vx.wrapping_mul(vx).wrapping_add(vy.wrapping_mul(vy)),
                    );
                    ctx.objects[obj_idx].facing = crate::physics::m3_arctangent(vx, vy);
                    ctx.objects[obj_idx].pitch = crate::physics::m3_arctangent(horiz, vz) as i16;
                }
                if (ctx.objects[obj_idx].flags & 0x100000) != 0 {
                    let sum = ctx.objects[obj_idx]
                        .vx
                        .wrapping_add(ctx.objects[obj_idx].vy)
                        .wrapping_add(ctx.objects[obj_idx].vz);
                    ctx.objects[obj_idx].facing = ctx.objects[obj_idx]
                        .facing
                        .wrapping_add((sum as u16).wrapping_shl(7));
                }
                move_flags = crate::physics::move_object_with_datum_ids(
                    &ctx.data.mesh.mesh,
                    ctx.data.mesh_flags,
                    ctx.data.mesh_ceiling,
                    &ctx.data.object_defs,
                    &ctx.data.skmd_defs,
                    ctx.scenery_grid,
                    ctx.objects,
                    obj_idx,
                    ctx.datum_ids.as_deref_mut(),
                );
                ctx.projectiles[idx].vx = ctx.objects[obj_idx].vx;
                ctx.projectiles[idx].vy = ctx.objects[obj_idx].vy;
                ctx.projectiles[idx].vz = ctx.objects[obj_idx].vz;

                if (def_flags & crate::data::PROJ_FLAG_GUIDED) != 0
                    && (ctx.projectiles[idx].flags & 0x10) != 0
                    && let Some(tpos) = ctx.projectiles[idx].target_pos
                {
                    let dist = crate::monsters::distance_2d(
                        ctx.objects[obj_idx].x,
                        ctx.objects[obj_idx].y,
                        tpos[0],
                        tpos[1],
                    );
                    let prev_min = ctx.projectiles[idx].min_target_dist;
                    if prev_min == -1 || dist < prev_min {
                        ctx.projectiles[idx].min_target_dist = dist;
                    } else if dist > prev_min + 0x40 {
                        action = 1;
                        ctx.projectiles[idx].guided_speed = 0;
                        ctx.objects[obj_idx].vx = 0;
                        ctx.objects[obj_idx].vy = 0;
                    }
                }

                if (move_flags & MOVE_FLAG_OBJECT) != 0 {
                    let other_obj_idx = (move_flags >> 16) as usize;
                    hit_object = Some(other_obj_idx);
                    if let Some(other) = ctx.objects.get(other_obj_idx)
                        && other.owner_type == 2
                        && let Some(hit_mi) = other.owner_index
                    {
                        hit_monster = Some(hit_mi);
                    }
                }

                if (move_flags & (MOVE_FLAG_ENTERED_MEDIA | MOVE_FLAG_EXITED_MEDIA)) != 0 {
                    let mut reaction: i32 = -1;
                    let media_type = i32::from(def.i16_at(0x0e));
                    if (0..3).contains(&media_type) {
                        reaction = media_type;
                    }
                    if (def_flags & 0x8000) != 0 {
                        reaction = 3;
                    }
                    if (def_flags & 0x100000) != 0 {
                        reaction = 4;
                    }
                    if (def_flags & 0x10000) != 0 {
                        reaction = 5;
                    }
                    if let Ok(r_idx) = usize::try_from(reaction)
                        && let Some(pg) = ctx
                            .data
                            .media_projectile_groups
                            .get(r_idx)
                            .copied()
                            .flatten()
                    {
                        let ox = ctx.objects[obj_idx].x;
                        let oy = ctx.objects[obj_idx].y;
                        let cell = mesh_cell(&ctx.data.mesh.mesh, ox >> 9, oy >> 9);
                        let params = ProjectileGroupParams {
                            flags: 0x3,
                            origin: [ox, oy, i32::from(cell.media_height)],
                            speed: 0,
                            vel: [
                                ctx.objects[obj_idx].vx,
                                ctx.objects[obj_idx].vy,
                                ctx.objects[obj_idx].vz.wrapping_abs().wrapping_mul(2),
                            ],
                            owner_monster: None,
                            owner_object: None,
                            visual_owner: None,
                        };
                        spawn_projectile_group_ctx(ctx, pg, obj_idx, params);
                    }
                }

                if (move_flags & MOVE_FLAG_ENTERED_MEDIA) != 0
                    && ctx.rng.draw(SITE_PROJ_MEDIA_IMPACT) <= def.u16_at(0x2e)
                {
                    action = 1;
                }

                if (move_flags & 0x17) != 0 {
                    if (move_flags & MOVE_FLAG_OBJECT) != 0 {
                        let other_obj_idx = (move_flags >> 16) as usize;
                        ctx.objects[obj_idx].owner_object = Some(other_obj_idx);
                    }
                    if ctx.rng.draw(SITE_PROJ_IMPACT) <= def.u16_at(0x2c) {
                        let dmg_type = def.u16_at(0x68);
                        let trigger = if dmg_type == 4 {
                            ctx.objects[obj_idx].vx >= 0x10
                                || ctx.objects[obj_idx].vy >= 0x10
                                || ctx.objects[obj_idx].vz >= 0x10
                        } else {
                            true
                        };
                        if trigger {
                            action = 1;
                        }
                    } else if (move_flags & 0x1) != 0
                        && let Some(raw_stain) = def.raw.get(0x64..0x68)
                    {
                        let txst_tag =
                            FourCC([raw_stain[0], raw_stain[1], raw_stain[2], raw_stain[3]]);
                        if txst_tag.0 != [0; 4] && txst_tag.0 != [0xff; 4] {
                            let o = &ctx.objects[obj_idx];
                            let last = ctx.projectiles[idx].last_stain_pos;
                            let dx = i64::from(o.x - last[0]);
                            let dy = i64::from(o.y - last[1]);
                            if dx * dx + dy * dy < 0x40 * 0x40 {
                                let _ = ctx.rng.draw(SITE_STAIN_MESH);
                                let _ = ctx.rng.draw(SITE_STAIN_MESH);
                                if let Some(events) = ctx.visual_events.as_deref_mut()
                                    && events.total_ground_stains < MAX_GROUND_STAINS
                                {
                                    events.ground_stains.push(M3GroundStain {
                                        tick: ctx.tick,
                                        x: o.x,
                                        y: o.y,
                                        txst_tag,
                                    });
                                    events.total_ground_stains += 1;
                                }
                                ctx.projectiles[idx].last_stain_pos = [o.x, o.y];
                            }
                        }
                    }
                    if (def_flags & 0x400) != 0 {
                        ctx.projectiles[idx].contrail_fraction = def.u16_at(0x54);
                    }
                }

                if (ctx.objects[obj_idx].flags & OBJ_FLAG_AT_REST) != 0 {
                    if (def_flags & 0x80000) == 0 {
                        crate::monsters::align_object_to_mesh(
                            &ctx.data.mesh.mesh,
                            &mut ctx.objects[obj_idx],
                            MeshHeightMode::Physical,
                        );
                    }
                    if (def_flags & 0x20) != 0 {
                        action = 1;
                    }
                    if (def_flags & 0x100) != 0 {
                        action = 3;
                    }
                }
            }

            if (def_flags & 0x10000) != 0
                && ((ctx.objects[obj_idx].flags & OBJ_FLAG_IN_MEDIA) != 0
                    || (weather_tick
                        && ctx.rng.draw(SITE_PROJ_WEATHER_DUD)
                            <= ctx.projectiles[idx].weather_dud_fraction))
            {
                action = 2;
            }

            let new_life = ctx.projectiles[idx].lifespan.wrapping_sub(1);
            ctx.projectiles[idx].lifespan = new_life;
            if new_life == 0 {
                action = if (def_flags & 0x1000) != 0 { 2 } else { 1 };
            }

            if (ctx.projectiles[idx].flags & 0x1) != 0 || (def_flags & 0x0400_0000) != 0 {
                action = 1;
            }

            if (move_flags & 0x17) != 0
                && action != 1
                && let Some(rebound_sound) = def.tag.rebound_sound
                && let Some(sink) = ctx.sound.as_mut()
            {
                let o = &ctx.objects[obj_idx];
                sink.emit(rebound_sound, Some([o.x, o.y, o.z]));
            }
        }

        match action {
            1 => {
                if (def_flags & 0x0080_0000) != 0 {
                    let keep = ctx.projectiles[idx].lifespan > 0;
                    detonate_projectile_ctx(
                        ctx,
                        idx,
                        0,
                        DetonationOpts {
                            keep,
                            ..DetonationOpts::default()
                        },
                    );
                } else {
                    let keep = (def_flags & 0x20000) != 0 || (move_flags & 0x40) != 0;
                    detonate_projectile_ctx(
                        ctx,
                        idx,
                        0,
                        DetonationOpts {
                            keep,
                            hit_monster,
                            hit_object,
                            ..DetonationOpts::default()
                        },
                    );
                }
            }
            2 => {
                dud_projectile_depth(ctx, idx, 0);
            }
            3 => {
                ctx.objects[obj_idx].owner_type = 4;
                ctx.objects[obj_idx].dormant_proj_tag = Some(def_tag);
                ctx.objects[obj_idx].dormant_visual_owner = ctx.projectiles[idx].visual_owner;
                ctx.objects[obj_idx].active_proj_tag = None;
                ctx.objects[obj_idx].flags |= 0x110;
                if let Some(d) = ctx.datum_ids.as_deref_mut() {
                    d.register_dormant_proj(obj_idx);
                }
                if let Some(events) = ctx.visual_events.as_deref_mut() {
                    events.dormant_projectiles.push(M3DormantProjectile {
                        def_tag,
                        object_index: obj_idx,
                        owner_monster: ctx.projectiles[idx].owner_monster,
                        visual_owner: ctx.projectiles[idx].visual_owner,
                    });
                }
                ctx.projectiles[idx].alive = false;
            }
            _ => {}
        }

        idx += 1;
    }
}
