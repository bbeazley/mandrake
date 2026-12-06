use super::*;

pub fn pick_skan_animation(
    data: &M3Data,
    rng: &mut M3Rng,
    obj: &mut M3Object,
    state_index: i16,
    anim_speed: i32,
) {
    let Some(skmd_id) = obj.skmd_tag else {
        return;
    };
    let Some(skan_id) = data.skmd_defs.get(&skmd_id).and_then(|s| s.skan_tag) else {
        obj.current_state = -1;
        obj.current_anim = None;
        obj.current_frame = -1;
        obj.anim_speed = anim_speed;
        obj.anim_accum = 0;
        return;
    };
    let Some(skan) = data.skan_defs.get(&skan_id) else {
        return;
    };
    let meta = data.skan_meta.get(&skan_id);

    if state_index < 0
        || (state_index as usize) >= skan.states.len()
        || skan.states[state_index as usize].total_weight == 0
    {
        if let Some(cur_anim) = obj.current_anim
            && let Some(anim) = skan.animations.get(usize::from(cur_anim))
            && i32::from(obj.current_frame) >= i32::from(anim.frame_count)
        {
            if obj.prev_anim.is_none() || obj.blend_weight < 0.5 {
                obj.prev_anim = Some(cur_anim);
                obj.prev_frame = anim.frame_count.saturating_sub(1) as i16;
            }
            obj.blend_weight = 1.0;
            obj.current_anim = None;
            obj.current_frame = -1;
        }
        obj.current_state = -1;
        return;
    }

    let state_idx = state_index as usize;
    let state = &skan.states[state_idx];
    let state_flags = meta
        .and_then(|m| m.state_flags.get(state_idx).copied())
        .unwrap_or(0);

    obj.current_state = if (state_flags & 0x1) != 0 {
        -1
    } else {
        state_index
    };

    if let Some(cur_anim) = obj.current_anim
        && let Some(anim) = skan.animations.get(usize::from(cur_anim))
        && i32::from(obj.current_frame) < i32::from(anim.frame_count) - 1
        && state.anims.iter().any(|a| a.anim_index == cur_anim)
    {
        return;
    }

    let mut chosen: Option<u16> = None;
    if (state_flags & 0x2) != 0
        && let Some(cur_anim) = obj.current_anim
        && state.anims.iter().any(|a| a.anim_index == cur_anim)
    {
        chosen = Some(cur_anim);
    }

    if chosen.is_none() {
        let mut pick = (u32::from(rng.draw(SITE_SKAN_ANIM)) % state.total_weight) as i32;
        for entry in &state.anims {
            pick -= i32::from(entry.weight);
            if pick < 0 {
                chosen = Some(entry.anim_index);
                break;
            }
        }
    }

    let Some(picked_anim) = chosen else {
        return;
    };

    if let Some(ca) = obj.current_anim
        && !obj.anim_just_changed
        && (obj.prev_anim.is_none() || obj.blend_weight < 0.5)
    {
        obj.prev_anim = Some(ca);
        let fc = skan
            .animations
            .get(usize::from(ca))
            .map_or(1, |a| i32::from(a.frame_count));
        let next_f = i32::from(obj.current_frame) + 1;
        obj.prev_frame = if next_f < fc { next_f } else { fc - 1 } as i16;
        obj.blend_weight = 1.0;
    }

    let new_anim_flags = skan
        .animations
        .get(usize::from(picked_anim))
        .map_or(0, |a| a.flags);

    obj.current_anim = Some(picked_anim);
    obj.current_frame = 0;
    obj.anim_speed = anim_speed;
    if let Some(pa) = obj.prev_anim {
        let prev_fc = skan
            .animations
            .get(usize::from(pa))
            .map_or(1, |a| i32::from(a.frame_count));
        let prev_at_end = i32::from(obj.prev_frame) >= prev_fc - 1;
        if pa == picked_anim && prev_at_end && (new_anim_flags & 0x1) != 0 {
            obj.blend_weight = 0.0;
        } else {
            obj.anim_accum = 0;
            let prev_blend = meta
                .and_then(|m| m.anim_blend.get(usize::from(pa)).copied())
                .unwrap_or([0.0; 3]);
            let new_blend = meta
                .and_then(|m| m.anim_blend.get(usize::from(picked_anim)).copied())
                .unwrap_or([0.0; 3]);
            let mut dur = if prev_at_end {
                prev_blend[2]
            } else {
                prev_blend[1]
            };
            if (new_anim_flags & 0x4) != 0 || new_blend[0] > dur {
                dur = new_blend[0];
            }
            obj.blend_duration = dur;
        }
    } else {
        obj.anim_accum = 0;
        obj.blend_weight = 0.0;
    }
    obj.anim_just_changed = true;
    obj.anim_origin = [obj.x, obj.y, obj.z];
    obj.anim_prev_facing = obj.facing;
}

pub fn set_object_skan_animation(
    data: &M3Data,
    rng: &mut M3Rng,
    obj: &mut M3Object,
    state_index: i16,
    anim_speed: i32,
) {
    if !obj.is_skeletal {
        obj.flags |= OBJ_FLAG_INACTIVE;
        return;
    }
    obj.flags &= !0xf;
    pick_skan_animation(data, rng, obj, state_index, anim_speed);
}

#[derive(Clone, Copy)]
pub struct SkanProjEvent {
    pub proj_tag: FourCC,
    pub pos: [i32; 3],
    pub inherited_part: Option<u16>,
}

pub(super) fn resolve_skmd_bone_slot(data: &M3Data, obj: &M3Object, skan_bone_idx: u16) -> u16 {
    let Some(skmd_id) = obj.skmd_tag else {
        return 0;
    };
    let Some(skmd) = data.skmd_defs.get(&skmd_id) else {
        return 0;
    };
    let Some(skan_id) = skmd.skan_tag else {
        return 0;
    };
    let Some(skan) = data.skan_defs.get(&skan_id) else {
        return 0;
    };
    let Some(part_bones) = skmd.part_bone_skan_indices.get(usize::from(obj.skmd_part)) else {
        return 0;
    };
    let mut cur = i32::from(skan_bone_idx);
    while cur >= 0 {
        if let Some(slot) = part_bones.iter().position(|&b| i32::from(b) == cur) {
            return slot as u16;
        }
        cur = skan.bones.get(cur as usize).map_or(-1, |b| b.parent_index);
    }
    0
}

pub(super) fn collect_skan_frame_proj_event(
    data: &M3Data,
    obj: &mut M3Object,
    header_words: [u16; 6],
    anim_idx: u16,
    frame_idx: usize,
    out: &mut Vec<SkanProjEvent>,
) {
    if (header_words[2] >> 12) == 6 {
        let w4 = header_words[4];
        let w5 = header_words[5];
        let tag = FourCC([(w4 >> 8) as u8, w4 as u8, (w5 >> 8) as u8, w5 as u8]);
        if tag.0 != [0, 0, 0, 0] && tag.0 != [0xff, 0xff, 0xff, 0xff] {
            let bone_idx = header_words[2] & 0x7ff;
            let bone_slot = resolve_skmd_bone_slot(data, obj, bone_idx);
            let inherited_part = data
                .proj_defs
                .get(&tag)
                .and_then(|pd| pd.tag.skmd_tag)
                .and_then(|target_skmd| {
                    let pos = obj
                        .attached_skmds
                        .iter()
                        .position(|a| a.bone_slot == bone_slot && a.skmd_tag == target_skmd)?;
                    Some(obj.attached_skmds.remove(pos).skmd_part)
                });
            let pos = crate::combat::eval_skeletal_bone_world_position(
                data,
                obj,
                anim_idx,
                frame_idx,
                i32::from(bone_idx),
            );
            out.push(SkanProjEvent {
                proj_tag: tag,
                pos,
                inherited_part,
            });
        }
    }
}

pub(super) fn handle_skan_frame_model_event(
    data: &M3Data,
    rng: &mut M3Rng,
    obj: &mut M3Object,
    header_words: [u16; 6],
) {
    let kind = header_words[2] >> 12;
    if kind == 2 {
        let w4 = header_words[4];
        let w5 = header_words[5];
        let tag = FourCC([(w4 >> 8) as u8, w4 as u8, (w5 >> 8) as u8, w5 as u8]);
        if tag.0 != [0, 0, 0, 0] && tag.0 != [0xff, 0xff, 0xff, 0xff] {
            let bone_slot = resolve_skmd_bone_slot(data, obj, header_words[2] & 0x7ff);
            let (child_part, _, _) =
                crate::setup::draw_skelmodel_instance(data, rng, Some(tag), None);
            obj.attached_skmds.insert(
                0,
                crate::setup::AttachedSkmd {
                    bone_slot,
                    skmd_tag: tag,
                    skmd_part: child_part,
                },
            );
        }
    } else if kind == 5 {
        let bone_slot = resolve_skmd_bone_slot(data, obj, header_words[2] & 0x7ff);
        obj.attached_skmds.retain(|a| a.bone_slot != bone_slot);
    }
}

pub(super) fn collect_skan_frame_sound_event(
    header_words: [u16; 6],
    pos: [i32; 3],
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
) {
    if (header_words[2] >> 12) == 1
        && let Some(sink) = sound
    {
        let w4 = header_words[4];
        let w5 = header_words[5];
        let tag = FourCC([(w4 >> 8) as u8, w4 as u8, (w5 >> 8) as u8, w5 as u8]);
        if tag.0 != [0, 0, 0, 0] && tag.0 != [0xff, 0xff, 0xff, 0xff] {
            sink.emit(tag, Some(pos));
        }
    }
}

pub fn step_skan_animation(data: &M3Data, rng: &mut M3Rng, obj: &mut M3Object) -> u32 {
    let mut ignored = Vec::new();
    step_skan_animation_with_events(data, rng, obj, &mut ignored, None)
}

pub(super) fn step_skan_animation_with_events(
    data: &M3Data,
    rng: &mut M3Rng,
    obj: &mut M3Object,
    spawn_events: &mut Vec<SkanProjEvent>,
    mut sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
) -> u32 {
    let Some(skmd_id) = obj.skmd_tag else {
        return 4;
    };
    let Some(skmd) = data.skmd_defs.get(&skmd_id) else {
        return 4;
    };
    let Some(skan_id) = skmd.skan_tag else {
        return 4;
    };
    let Some(skan) = data.skan_defs.get(&skan_id) else {
        return 4;
    };
    let meta = data.skan_meta.get(&skan_id);

    obj.anim_just_changed = false;
    let Some(cur_anim_idx) = obj.current_anim else {
        return 4;
    };
    let Some(anim) = skan.animations.get(usize::from(cur_anim_idx)) else {
        return 4;
    };

    let mut result_flags = 0u32;
    if obj.current_frame == 0
        && obj.anim_accum == 0
        && let Some(frame0) = anim.frames.first()
    {
        if frame0.header_words[2] != 0xffff && (frame0.header_words[2] & 0x0800) != 0 {
            result_flags |= 2;
        }
        collect_skan_frame_proj_event(
            data,
            obj,
            frame0.header_words,
            cur_anim_idx,
            0,
            spawn_events,
        );
        handle_skan_frame_model_event(data, rng, obj, frame0.header_words);
        collect_skan_frame_sound_event(
            frame0.header_words,
            [obj.x, obj.y, obj.z],
            sound.as_deref_mut(),
        );
    }

    if (anim.flags & 0x2) != 0 {
        let mut dist = distance_2d(obj.x, obj.y, obj.anim_origin[0], obj.anim_origin[1]);
        let (scale_mul, scale_shift) = skmd
            .part_motion_scale
            .get(usize::from(obj.skmd_part))
            .copied()
            .unwrap_or((1, 0));

        while let Some(ca) = obj.current_anim {
            let Some(a) = skan.animations.get(usize::from(ca)) else {
                break;
            };
            if (a.flags & 0x2) == 0 {
                break;
            }
            let fidx = obj.current_frame.max(0) as usize;
            if (result_flags & 1) != 0
                && let Some(frame) = a.frames.get(fidx)
            {
                if frame.header_words[2] != 0xffff && (frame.header_words[2] & 0x0800) != 0 {
                    result_flags |= 2;
                }
                collect_skan_frame_proj_event(
                    data,
                    obj,
                    frame.header_words,
                    ca,
                    fidx,
                    spawn_events,
                );
                handle_skan_frame_model_event(data, rng, obj, frame.header_words);
                collect_skan_frame_sound_event(
                    frame.header_words,
                    [obj.x, obj.y, obj.z],
                    sound.as_deref_mut(),
                );
            }
            let frame_disp = a.frames.get(fidx).map_or(0i32, |f| {
                let raw =
                    ((u32::from(f.header_words[0]) << 16) | u32::from(f.header_words[1])) as i32;
                raw >> 7
            });
            let scaled = (i32::from(obj.scale).wrapping_mul(frame_disp)) >> 8;
            let frame_dist = (i32::from(scale_mul).wrapping_mul(scaled)) >> (scale_shift & 0x1f);
            let rem =
                ((frame_dist << 16).wrapping_sub(obj.anim_accum.wrapping_mul(frame_dist))) >> 16;

            if rem > dist {
                if frame_dist != 0 {
                    obj.anim_accum = obj.anim_accum.wrapping_add((dist << 16) / frame_dist);
                }
                break;
            }
            dist -= rem;
            obj.anim_accum = 0;
            obj.current_frame = obj.current_frame.wrapping_add(1);
            result_flags |= 1;

            if i32::from(obj.current_frame) >= i32::from(a.frame_count) {
                result_flags |= 4;
                obj.anim_finished = true;
                let st = obj.current_state;
                let spd = obj.anim_speed;
                pick_skan_animation(data, rng, obj, st, spd);
                if obj.current_anim.is_none() {
                    break;
                }
            }
        }
        if (result_flags & 4) == 0 && obj.blend_weight > 0.0 && obj.blend_duration > 0.0 {
            obj.blend_weight =
                (obj.blend_weight + (-1.0f32 / 30.0f32) / obj.blend_duration).max(0.0);
        }
        obj.anim_origin = [obj.x, obj.y, obj.z];
        obj.anim_prev_facing = obj.facing;
        return result_flags;
    }

    if (anim.flags & 0x8) != 0 {
        let raw_diff = obj.facing.wrapping_sub(obj.anim_prev_facing);
        let mut turn_rem: u32 = if raw_diff >= 0x8000 {
            0x10000 - u32::from(raw_diff)
        } else {
            u32::from(raw_diff)
        };

        while let Some(ca) = obj.current_anim {
            let Some(a) = skan.animations.get(usize::from(ca)) else {
                break;
            };
            if (a.flags & 0x8) == 0 {
                break;
            }
            let fidx = obj.current_frame.max(0) as usize;
            if (result_flags & 1) != 0
                && let Some(frame) = a.frames.get(fidx)
            {
                if frame.header_words[2] != 0xffff && (frame.header_words[2] & 0x0800) != 0 {
                    result_flags |= 2;
                }
                collect_skan_frame_proj_event(
                    data,
                    obj,
                    frame.header_words,
                    ca,
                    fidx,
                    spawn_events,
                );
                handle_skan_frame_model_event(data, rng, obj, frame.header_words);
                collect_skan_frame_sound_event(
                    frame.header_words,
                    [obj.x, obj.y, obj.z],
                    sound.as_deref_mut(),
                );
            }
            let frame_ang = a
                .frames
                .get(fidx)
                .map_or(0i32, |f| i32::from(f.header_words[1]));
            let rem = (((0x10000i32.wrapping_sub(obj.anim_accum)).wrapping_mul(frame_ang)) >> 16)
                as u16 as u32;
            if rem > turn_rem {
                if frame_ang != 0 {
                    obj.anim_accum = obj
                        .anim_accum
                        .wrapping_add(((turn_rem as i32) << 16) / frame_ang);
                }
                break;
            }
            turn_rem = (turn_rem.wrapping_sub(rem)) & 0xffff;
            obj.anim_accum = 0;
            obj.current_frame = obj.current_frame.wrapping_add(1);
            result_flags |= 1;

            if i32::from(obj.current_frame) >= i32::from(a.frame_count) {
                result_flags |= 4;
                obj.anim_finished = true;
                let st = obj.current_state;
                let spd = obj.anim_speed;
                pick_skan_animation(data, rng, obj, st, spd);
                if obj.current_anim.is_none() {
                    break;
                }
            } else if let Some(frame) = a.frames.get(obj.current_frame.max(0) as usize)
                && frame.header_words[2] != 0xffff
                && (frame.header_words[2] & 0x0800) != 0
            {
                result_flags |= 2;
            }
        }
        if (result_flags & 4) == 0 && obj.blend_weight > 0.0 && obj.blend_duration > 0.0 {
            obj.blend_weight =
                (obj.blend_weight + (-1.0f32 / 30.0f32) / obj.blend_duration).max(0.0);
        }
        obj.anim_origin = [obj.x, obj.y, obj.z];
        obj.anim_prev_facing = obj.facing;
        return result_flags;
    }

    let fps = meta
        .and_then(|m| m.anim_fps.get(usize::from(cur_anim_idx)).copied())
        .unwrap_or(0);
    let prod = i32::from(fps).wrapping_mul(obj.anim_speed);
    let step = (prod / 30) >> 8;
    let mut accum = obj.anim_accum.wrapping_add(step);

    loop {
        if obj.current_frame < 0 {
            obj.current_frame = 0;
        }
        let Some(ca) = obj.current_anim else {
            break;
        };
        let Some(a) = skan.animations.get(usize::from(ca)) else {
            break;
        };
        if i32::from(obj.current_frame) >= i32::from(a.frame_count) {
            result_flags |= 4;
            obj.anim_finished = true;
            let st = obj.current_state;
            let spd = obj.anim_speed;
            pick_skan_animation(data, rng, obj, st, spd);
            if obj.current_anim.is_none() {
                break;
            }
        }
        let Some(ca) = obj.current_anim else {
            break;
        };
        if (result_flags & 1) != 0
            && let Some(a) = skan.animations.get(usize::from(ca))
            && let Some(frame) = a.frames.get(obj.current_frame.max(0) as usize)
        {
            if frame.header_words[2] != 0xffff && (frame.header_words[2] & 0x0800) != 0 {
                result_flags |= 2;
            }
            collect_skan_frame_proj_event(
                data,
                obj,
                frame.header_words,
                ca,
                obj.current_frame.max(0) as usize,
                spawn_events,
            );
            handle_skan_frame_model_event(data, rng, obj, frame.header_words);
            collect_skan_frame_sound_event(
                frame.header_words,
                [obj.x, obj.y, obj.z],
                sound.as_deref_mut(),
            );
        }
        if accum < 0x10000 {
            break;
        }
        accum -= 0x10000;
        obj.current_frame = obj.current_frame.wrapping_add(1);
        result_flags |= 1;
    }
    obj.anim_accum = accum;
    if (result_flags & 4) == 0 && obj.blend_weight > 0.0 && obj.blend_duration > 0.0 {
        obj.blend_weight = (obj.blend_weight + (-1.0f32 / 30.0f32) / obj.blend_duration).max(0.0);
    }
    obj.anim_origin = [obj.x, obj.y, obj.z];
    obj.anim_prev_facing = obj.facing;
    result_flags
}

pub fn animate_object(data: &M3Data, rng: &mut M3Rng, obj: &mut M3Object) -> u32 {
    let mut ignored = Vec::new();
    animate_object_with_events(data, rng, obj, &mut ignored)
}

pub fn animate_object_with_events(
    data: &M3Data,
    rng: &mut M3Rng,
    obj: &mut M3Object,
    spawn_events: &mut Vec<SkanProjEvent>,
) -> u32 {
    animate_object_with_events_and_sound(data, rng, obj, spawn_events, None)
}

pub fn animate_object_with_events_and_sound(
    data: &M3Data,
    rng: &mut M3Rng,
    obj: &mut M3Object,
    spawn_events: &mut Vec<SkanProjEvent>,
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
) -> u32 {
    if (obj.flags & OBJ_FLAG_INACTIVE) != 0 {
        return 0;
    }
    let res = if obj.is_skeletal {
        step_skan_animation_with_events(data, rng, obj, spawn_events, sound)
    } else {
        0
    };
    obj.flags = (obj.flags & !0xf) | (res & 0xf);
    res
}

pub fn spawn_skan_event_projectiles(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<crate::projectiles::M3Projectile>,
    obj_idx: usize,
    events: &[SkanProjEvent],
) -> Vec<usize> {
    spawn_skan_event_projectiles_with_id(data, rng, objects, projectiles, obj_idx, events, None)
}

pub(crate) fn spawn_skan_event_projectiles_with_id(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<crate::projectiles::M3Projectile>,
    obj_idx: usize,
    events: &[SkanProjEvent],
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
) -> Vec<usize> {
    let parent_visual_owner = (objects[obj_idx].owner_type == 3)
        .then_some(objects[obj_idx].owner_index)
        .flatten()
        .and_then(|pi| projectiles.get(pi))
        .and_then(|p| p.visual_owner);
    let mut spawned = Vec::new();
    for &ev in events {
        let mut spawn_pos = ev.pos;
        let mut auto_target_monster: Option<usize> = None;
        let mut auto_target_obj: Option<usize> = None;
        if let Some(pdef) = data.proj_defs.get(&ev.proj_tag) {
            if (pdef.tag.flags & crate::data::PROJ_FLAG_AUTO_TARGET) != 0 {
                let Some((tmi, toi)) = crate::projectiles::find_auto_target_monster(
                    data,
                    objects,
                    datum_ids.as_deref().map(|d| &d.object_grid),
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
        if let Some(pidx) = crate::projectiles::spawn_projectile_inherited_attachment_with_id(
            data,
            rng,
            objects,
            projectiles,
            ev.proj_tag,
            crate::projectiles::ProjectileSpawn {
                x: spawn_pos[0],
                y: spawn_pos[1],
                z: spawn_pos[2],
                facing: 0,
                vx: 0,
                vy: 0,
                vz: 0,
            },
            ev.inherited_part,
            datum_ids.as_deref_mut(),
        ) {
            projectiles[pidx].target_monster = auto_target_monster;
            if projectiles[pidx].visual_owner.is_none() {
                projectiles[pidx].visual_owner = parent_visual_owner;
            }
            if let Some(pdef) = data.proj_defs.get(&ev.proj_tag) {
                if (pdef.tag.flags & crate::data::PROJ_FLAG_MARK_TARGET) != 0
                    && let Some(toi) = auto_target_obj
                {
                    objects[toi].flags |= 0x0200_0000;
                }
                if (pdef.tag.flags & crate::data::PROJ_FLAG_LIGHTNING) != 0 {
                    let origin_obj = (objects[obj_idx].owner_type == 2).then_some(obj_idx);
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
                            origin_obj,
                            Some(toi),
                            dest,
                        )
                    } else {
                        false
                    };
                    if !ok {
                        let p_obj = projectiles[pidx].object_index;
                        projectiles[pidx].alive = false;
                        crate::projectiles::free_projectile_object(
                            datum_ids.as_deref_mut(),
                            objects,
                            p_obj,
                        );
                        continue;
                    }
                }
            }
            spawned.push(pidx);
        }
    }
    spawned
}
