use super::*;

pub fn kill_monster(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    monsters: &mut [M3Monster],
    projectiles: &mut Vec<M3Projectile>,
    monster_index: usize,
    death_kind: u32,
) {
    let mut team_stats = HashMap::new();
    let mut ctx = M3SimCtx::minimal(
        0,
        data,
        rng,
        objects,
        monsters,
        projectiles,
        &mut team_stats,
    );
    kill_monster_ctx(&mut ctx, monster_index, death_kind, None, None);
}

pub(crate) fn kill_monster_ctx(
    ctx: &mut M3SimCtx<'_>,
    monster_index: usize,
    death_kind: u32,
    dmg: Option<&crate::data::DamageDef>,
    impact: Option<([i32; 3], i32)>,
) {
    let (mons_tag, obj_idx, victim_action, dead_visual) = {
        let m = &mut ctx.monsters[monster_index];
        if !m.alive {
            return;
        }
        m.alive = false;
        m.flags |= crate::monsters::MONS_FLAG_INACTIVE;
        (
            m.monster_tag,
            m.object_index,
            m.action,
            (m.team, m.unit_tag),
        )
    };
    let Some(mons) = ctx.data.monster_defs.get(&mons_tag) else {
        ctx.objects[obj_idx].flags |= crate::physics::OBJ_FLAG_INACTIVE;
        return;
    };

    let object_generation = ctx.objects[obj_idx].generation;
    let skelmodel_id = ctx.objects[obj_idx].skelmodel_id;

    let mut prgr = mons.prgr_melee_death;
    let mut is_gibbed = false;
    if prgr.is_none() {
        prgr = mons.prgr_exploding;
        is_gibbed = prgr.is_some();
    } else if mons.prgr_exploding.is_some() {
        let prob = match death_kind {
            DEATH_EXPLODE => 0x4ccc,
            DEATH_VAPORIZE => 0xcccc,
            _ => 0,
        };
        if ctx.rng.draw(SITE_KILL_EXPLODE) < prob {
            prgr = mons.prgr_exploding;
            is_gibbed = true;
        }
    }

    let (origin, speed) = impact.unwrap_or_else(|| {
        let o = &ctx.objects[obj_idx];
        ([o.x, o.y, o.z], 0x28)
    });
    let mut params = ProjectileGroupParams {
        flags: 0,
        origin,
        speed,
        vel: [0, 0, 0],
        owner_monster: None,
        owner_object: None,
        visual_owner: Some(dead_visual),
    };

    let mut from_behind = false;
    if ctx.objects[obj_idx].is_skeletal {
        from_behind = {
            let o = &ctx.objects[obj_idx];
            let t = trig_tables();
            let idx = (usize::from(o.facing.wrapping_add(0x20)) >> 6) & 0x3ff;
            // The original engine multiplies X by sine and Y by cosine here.
            let s = i32::from(t.sine[idx]);
            let c = i32::from(t.cosine[idx]);
            let dot = origin[0]
                .wrapping_mul(s)
                .wrapping_add(origin[1].wrapping_mul(c))
                .wrapping_add(
                    o.x.wrapping_neg()
                        .wrapping_mul(s)
                        .wrapping_add(o.y.wrapping_neg().wrapping_mul(c)),
                );
            dot < 0
        };
        let death_slot = match death_kind {
            DEATH_EXPLODE => {
                if from_behind {
                    0x10usize
                } else {
                    0x11usize
                }
            }
            DEATH_VAPORIZE => 0x12usize,
            0x30 => 0x0eusize + (ctx.rng.draw_scaled(SITE_SKAN_ANIM, 5) as usize),
            _ => {
                if from_behind {
                    0x0eusize
                } else {
                    0x0fusize
                }
            }
        };
        if let Some(state_idx) =
            resolve_death_state_index(ctx.data, &ctx.objects[obj_idx], mons, death_slot)
        {
            crate::monsters::set_object_skan_animation(
                ctx.data,
                ctx.rng,
                &mut ctx.objects[obj_idx],
                state_idx,
                0x10000,
            );
        }
        params.flags |= 0x200;
    }

    if let Some(d) = dmg {
        if d.damage_type == 8 || d.damage_type == 9 {
            params.flags |= 0x8;
        }
        if d.damage_type == 10 {
            params.flags |= 0x100;
        }
        if (d.flags & 0x200) != 0 {
            params.flags |= 0x20;
        }
    }
    if death_kind == 0x30 {
        params.flags |= 0x500;
    }
    if victim_action == crate::monsters::ACTION_ACTION_15 {
        params.flags |= 0x14;
    }
    if victim_action == crate::monsters::ACTION_DYING {
        params.flags |= 0x10;
    }

    if let Some(events) = ctx.visual_events.as_deref_mut() {
        events.push_death_event(M3DeathVisualEvent {
            tick: ctx.tick,
            object_index: obj_idx,
            object_generation,
            monster_index,
            monster_tag: mons_tag,
            skelmodel_id,
            death_kind,
            is_gibbed,
            impact_origin: origin,
            impact_speed: speed,
            from_behind,
        });
    }

    if let Some(pg) = prgr {
        spawn_projectile_group_ctx(ctx, pg, obj_idx, params);
    }

    params.speed = params.speed.max(0xa);
    if let Some(ammo_proj) = mons.proj_ammo
        && ((mons.flags & 0x40000) == 0
            || ((params.flags & 0x20) != 0
                && ctx
                    .data
                    .proj_defs
                    .get(&ammo_proj)
                    .is_some_and(|p| matches!(p.i16_at(0x32), 8 | 9))))
    {
        let mut ammo_inherited = if (params.flags & 0x200) != 0 {
            InheritedSkmd::from_object(ctx.data, &ctx.objects[obj_idx])
        } else {
            None
        };
        while ctx.monsters[monster_index].ammo_remaining > 0 {
            ctx.monsters[monster_index].ammo_remaining -= 1;
            spawn_projectile_group_part(
                ctx.data,
                ctx.rng,
                ctx.objects,
                ctx.projectiles,
                obj_idx,
                params,
                ammo_proj,
                0x80,
                0x80,
                0,
                ammo_inherited.as_mut(),
                ctx.sound.as_mut(),
                ctx.datum_ids.as_deref_mut(),
            );
        }
    }

    if let Some(coi) = ctx.monsters[monster_index].carried_object.take()
        && let Some(carried_proj) = ctx.objects.get(coi).and_then(|o| o.dormant_proj_tag)
    {
        let mut drop_params = params;
        drop_params.owner_monster = Some(monster_index);
        drop_params.owner_object = Some(coi);
        let mut carried_inherited = if (params.flags & 0x200) != 0 {
            InheritedSkmd::from_object(ctx.data, &ctx.objects[obj_idx])
        } else {
            None
        };
        if let Some(pidx) = spawn_projectile_group_part(
            ctx.data,
            ctx.rng,
            ctx.objects,
            ctx.projectiles,
            obj_idx,
            drop_params,
            carried_proj,
            0x80,
            0x80,
            0,
            carried_inherited.as_mut(),
            ctx.sound.as_mut(),
            ctx.datum_ids.as_deref_mut(),
        ) {
            adopt_dormant_projectile_object(
                ctx.objects,
                ctx.projectiles,
                ctx.datum_ids.as_deref_mut(),
                coi,
                pidx,
                0,
            );
        }
    }

    ctx.objects[obj_idx].flags |= crate::physics::OBJ_FLAG_INACTIVE;
    retarget_after_kill(
        ctx.data,
        ctx.rng,
        ctx.objects,
        ctx.monsters,
        monster_index,
        impact.is_some(),
    );
    for p in ctx.projectiles.iter_mut() {
        let owned_by_dead = p.owner_monster == Some(monster_index)
            || ctx
                .objects
                .get(p.object_index)
                .is_some_and(|o| o.owner_object == Some(obj_idx));
        if owned_by_dead {
            p.visual_owner.get_or_insert(dead_visual);
        }
        if p.owner_monster == Some(monster_index) {
            p.owner_monster = None;
        }
        if p.target_monster == Some(monster_index) {
            p.target_monster = None;
        }
    }
    if let Some(events) = ctx.visual_events.as_deref_mut() {
        for d in &mut events.dormant_projectiles {
            if d.owner_monster == Some(monster_index) {
                d.visual_owner.get_or_insert(dead_visual);
                d.owner_monster = None;
                if let Some(obj) = ctx.objects.get_mut(d.object_index) {
                    obj.dormant_visual_owner.get_or_insert(dead_visual);
                }
            }
        }
    }
    ctx.monsters[monster_index].identifier = 0;
    crate::setup::delete_object_slot_opt(ctx.datum_ids.as_deref_mut(), ctx.objects, obj_idx);
}

pub fn retarget_after_kill(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    monster_index: usize,
    use_standing_action: bool,
) {
    for oi in 0..monsters.len() {
        if !monsters[oi].alive
            || (monsters[oi].flags & crate::monsters::MONS_FLAG_INACTIVE) != 0
            || (use_standing_action
                && (monsters[oi].flags & crate::monsters::MONS_FLAG_HAS_TARGET) == 0)
            || monsters[oi].target != Some(monster_index)
        {
            continue;
        }
        let next_tgt =
            crate::combat::find_nearest_target(data, objects, monsters, oi, Some(monster_index))
                .or_else(|| {
                    crate::combat::find_nearest_target_around_excluded(
                        data,
                        objects,
                        monsters,
                        oi,
                        monster_index,
                    )
                });
        if let Some(next_tgt) = next_tgt {
            let mut fl = monsters[oi].flags & 0xdf5e_fff1;
            if (fl & crate::monsters::MONS_FLAG_TEMP_DEST) == 0 {
                fl &= !crate::monsters::MONS_FLAG_CHASING;
            }
            fl |= 0x8000;
            monsters[oi].flags = fl;
            monsters[oi].flags2 &= !0x8020;
            monsters[oi].target = None;
            let blocked = (monsters[oi].flags2 & 0x100) != 0
                || !crate::combat::are_hostile(data, monsters, oi, next_tgt)
                || (monsters[oi].flags & crate::monsters::MONS_FLAG_MAP_ACTION_MOVE) != 0;
            if blocked {
                monsters[oi].flags2 &= !0x4000;
            } else {
                let my_class = data
                    .monster_defs
                    .get(&monsters[oi].monster_tag)
                    .map_or(0, |d| d.monster_class());
                let other_class = data
                    .monster_defs
                    .get(&monsters[next_tgt].monster_tag)
                    .map_or(0, |d| d.monster_class());
                let retreat = match my_class {
                    4..=6 => true,
                    0 | 3 => other_class == 2,
                    2 => true,
                    _ => false,
                };
                let oidx = monsters[oi].object_index;
                objects[oidx].flags &= !0x0080_0000;
                fl = (fl & 0xde2e_fe7f) | 0x8029;
                if retreat {
                    fl |= 0x0008_0000;
                } else {
                    fl &= !0x0008_0000;
                }
                monsters[oi].flags = fl;
                monsters[oi].flags2 &= 0xffff_7fdf;
                monsters[oi].special_requested = false;
                monsters[oi].target = Some(next_tgt);
            }
        } else {
            let mut fl = monsters[oi].flags & 0xdf5e_fff1;
            if (fl & crate::monsters::MONS_FLAG_TEMP_DEST) == 0 {
                fl &= !crate::monsters::MONS_FLAG_CHASING;
            }
            monsters[oi].flags = fl | 0x8000;
            monsters[oi].flags2 &= !0x8020;
            monsters[oi].target = None;
            if !(8..=17).contains(&monsters[oi].action) {
                crate::monsters::set_monster_action(
                    data,
                    rng,
                    objects,
                    monsters,
                    oi,
                    crate::monsters::ACTION_STANDING,
                    0,
                );
            }
            monsters[oi].waypoint_count = 0;
            monsters[oi].flags &= !0x1000;
            monsters[oi].flags2 &= !0x4000;
        }
    }
}
