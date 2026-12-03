use mandrake_common::FourCC;
use mandrake_math::engine::trig_tables;
use mandrake_tag::mesh::MeshTag;

use crate::data::M3Data;
use crate::physics::{
    MOVE_FLAG_BOUNDS, OBJ_FLAG_INACTIVE, isqrt, m3_arctangent as arctangent, mesh_cell,
};
use crate::projectiles::SITE_SKAN_ANIM;
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};

pub const ACTION_STANDING: u8 = 1;
pub const ACTION_CELEBRATING: u8 = 2;
pub const ACTION_TAUNTING: u8 = 3;
pub const ACTION_MOVING: u8 = 4;
pub const ACTION_TURNING: u8 = 5;
pub const ACTION_TURNING_TO_MOVE: u8 = 6;
pub const ACTION_TURNING_TO_ATTACK: u8 = 7;
pub const ACTION_ATTACKING: u8 = 8;
pub const ACTION_FLINCHING: u8 = 9;
pub const ACTION_PICKING_UP: u8 = 10;
pub const ACTION_FALLING_11: u8 = 11;
pub const ACTION_FALLING_12: u8 = 12;
pub const ACTION_DYING: u8 = 13;
pub const ACTION_DEAD: u8 = 14;
pub const ACTION_ACTION_15: u8 = 15;
pub const ACTION_ACTION_16: u8 = 16;
pub const ACTION_ACTION_17: u8 = 17;

pub const MONS_FLAG_CHASING: u32 = 0x0000_0001;
pub const MONS_FLAG_MAP_ACTION_MOVE: u32 = 0x0000_0002;
pub const MONS_FLAG_HAS_TARGET: u32 = 0x0000_0008;
pub const MONS_FLAG_TEMP_DEST: u32 = 0x0000_0010;
pub const MONS_FLAG_RECALC_PATH: u32 = 0x0000_0020;
pub const MONS_FLAG_STOP: u32 = 0x0000_0040;
pub const MONS_FLAG_AT_DEST: u32 = 0x0000_0080;
pub const MONS_FLAG_LOOP_WAYPOINTS: u32 = 0x0000_0200;
pub const MONS_FLAG_PINGPONG_WAYPOINTS: u32 = 0x0000_0400;
pub const MONS_FLAG_REVERSE_WAYPOINTS: u32 = 0x0000_0800;
pub const MONS_FLAG_FACE_GOAL: u32 = 0x0000_1000;
pub const MONS_FLAG_PICKUP_GOAL: u32 = 0x0000_4000;
pub const MONS_FLAG_USER_CONTROLLED: u32 = 0x0800_0000;
pub const MONS_FLAG_UNCONTROLLABLE: u32 = 0x1000_0000;
pub const MONS_FLAG_INACTIVE: u32 = 0x4000_0000;
pub const MONS_FLAG_IMMOVABLE: u32 = 0x8000_0000;

pub const SITE_MONSTER_IDLE_SPEED: u32 = 60;
pub const SITE_MONSTER_SET_ACTION_IDLE: u32 = 61;
pub const SITE_MONSTER_SET_ACTION_CELEBRATE: u32 = 62;
pub const SITE_MONSTER_SET_ACTION_TAUNT: u32 = 63;
pub const SITE_MONSTER_WIN_CELEBRATE: u32 = 64;
pub const SITE_MONSTER_TAUNT_REPS: u32 = 76;
pub const SITE_MONSTER_PARALYSIS_DURATION: u32 = 81;
pub const SITE_ARTIFACT_CHARGES: u32 = 84;
pub const SITE_MODEL_ANIM_WIND_TIMER: u32 = 65;
pub const SITE_MODEL_ANIM_WIND_X: u32 = 66;
pub const SITE_MODEL_ANIM_WIND_Y: u32 = 67;
pub const SITE_MODEL_ANIM_WIND_Z: u32 = 68;
pub const SITE_FIRE_CLOCK: u32 = 69;

#[derive(Debug, Clone, Default)]
pub struct ModelAnimationState {
    pub timer_base: i32,
    pub timer_range: i32,
    pub step: i32,
    pub base: [i32; 3],
    pub range: [i32; 3],
    pub timer: i32,
    pub current: [i32; 3],
    pub target: [i32; 3],
}

pub fn init_model_animations(
    def: Option<crate::data::WindDef>,
    rng: &mut M3Rng,
) -> Option<ModelAnimationState> {
    let def = def?;
    let extra = if def.timer_range > 0 {
        rng.draw_scaled(SITE_MODEL_ANIM_WIND_TIMER, def.timer_range)
    } else {
        0
    };
    let timer = def.timer_base + extra;
    let sites = [
        SITE_MODEL_ANIM_WIND_X,
        SITE_MODEL_ANIM_WIND_Y,
        SITE_MODEL_ANIM_WIND_Z,
    ];
    let mut target = [0i32; 3];
    for i in 0..3 {
        let r = def.range[i] >> 8;
        let delta = if r > 0 {
            rng.draw_scaled(sites[i], r)
        } else {
            0
        };
        target[i] = ((def.base[i] >> 8) + delta) << 8;
    }
    Some(ModelAnimationState {
        timer_base: def.timer_base,
        timer_range: def.timer_range,
        step: def.step,
        base: def.base,
        range: def.range,
        timer,
        current: target,
        target,
    })
}

pub fn reset_fire_clock(rng: &mut M3Rng) -> i32 {
    rng.draw_scaled(SITE_FIRE_CLOCK, 150) + 120
}

pub fn update_fire_clock(mesh_flags: u32, fire_clock: &mut i32, rng: &mut M3Rng) {
    if (mesh_flags & 0x0100_0000) == 0 {
        return;
    }
    *fire_clock -= 1;
    if *fire_clock <= 0 {
        *fire_clock = reset_fire_clock(rng);
    }
}

fn step_toward(cur: &mut i32, target: i32, step: i32) {
    if *cur > target {
        *cur = (*cur - step).max(target);
    } else if *cur < target {
        *cur = (*cur + step).min(target);
    }
}

pub fn update_model_animations(state: &mut Option<ModelAnimationState>, rng: &mut M3Rng) {
    let Some(s) = state.as_mut() else {
        return;
    };
    s.timer -= 1;
    if s.timer <= 0 {
        let extra = if s.timer_range > 0 {
            rng.draw_scaled(SITE_MODEL_ANIM_WIND_TIMER, s.timer_range)
        } else {
            0
        };
        s.timer = s.timer_base + extra;

        let sites = [
            SITE_MODEL_ANIM_WIND_X,
            SITE_MODEL_ANIM_WIND_Y,
            SITE_MODEL_ANIM_WIND_Z,
        ];
        for i in 0..3 {
            let r = s.range[i] >> 8;
            let delta = if r > 0 {
                rng.draw_scaled(sites[i], r)
            } else {
                0
            };
            s.target[i] = ((s.base[i] >> 8) + delta) << 8;
        }
    }
    for i in 0..3 {
        step_toward(&mut s.current[i], s.target[i], s.step);
    }
}

pub fn angle_delta(from: u16, to: u16) -> i32 {
    let mut diff = i32::from(to) - i32::from(from);
    if diff > 0x7fff {
        diff -= 0x10000;
    }
    if diff < -0x7fff {
        diff += 0x10000;
    }
    diff
}

pub fn distance_2d(ax: i32, ay: i32, bx: i32, by: i32) -> i32 {
    let dx = ax.wrapping_sub(bx);
    let dy = ay.wrapping_sub(by);
    if dx >= 0x7fff || dx <= -0x8000 || dy >= 0x7fff || dy <= -0x8000 {
        return 0x7fff;
    }
    isqrt(dx * dx + dy * dy).min(0x7fff)
}

pub fn get_mesh_terrain_type(mesh: &MeshTag, x: i32, y: i32) -> usize {
    let cx = x >> 9;
    let cy = y >> 9;
    let fx = x & 0x1ff;
    let fy = y & 0x1ff;
    let tri = if ((cx ^ cy) & 1) != 0 {
        if fy < 0x200 - fx { 2 } else { 3 }
    } else if fy > fx {
        0
    } else {
        1
    };
    let cell = mesh_cell(mesh, cx, cy);
    if (tri & 1) != 0 {
        usize::from(cell.flags & 0xf)
    } else {
        usize::from((cell.flags >> 4) & 0xf)
    }
}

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

fn resolve_skmd_bone_slot(data: &M3Data, obj: &M3Object, skan_bone_idx: u16) -> u16 {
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

fn collect_skan_frame_proj_event(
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

fn handle_skan_frame_model_event(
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

fn collect_skan_frame_sound_event(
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

fn step_skan_animation_with_events(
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

fn advance_monster_waypoint_with_ma(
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
fn apply_pickup_result(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    projectiles: &mut [crate::projectiles::M3Projectile],
    mi: usize,
    tidx: usize,
    kind: u32,
    datum_ids: Option<&mut crate::setup::DatumIds>,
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

fn within_pickup_distance(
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
fn monster_picking_up(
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
fn monster_activating_object(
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

fn monster_is_at_destination_with_ma(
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
fn monster_paralyzed_with_projectiles_id(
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

fn mesh_slope_angle(
    mesh: &mandrake_tag::mesh::MeshTag,
    x: i32,
    y: i32,
    mode: crate::physics::MeshHeightMode,
    angle: u16,
    radius: i16,
) -> i16 {
    let r = i32::from(radius);
    let idx = (angle.wrapping_add(0x20) >> 6) as usize;
    let t = trig_tables();
    let dx = (i32::from(t.cosine[idx]) * r) >> 14;
    let dy = (i32::from(t.sine[idx]) * r) >> 14;
    let max_x = (i32::from(mesh.cell_width) - 2) * 0x200;
    let max_y = (i32::from(mesh.cell_height) - 2) * 0x200;
    let px = x + dx;
    let py = y + dy;
    if px > 0x200 && px < max_x && py > 0x200 && py < max_y {
        let qx = x - dx;
        let qy = y - dy;
        if qx > 0x200 && qx < max_x && qy > 0x200 && qy < max_y {
            let h1 = crate::physics::get_mesh_height(mesh, px, py, mode) as i16;
            let h2 = crate::physics::get_mesh_height(mesh, qx, qy, mode) as i16;
            return arctangent(r * 2, i32::from(h1) - i32::from(h2)) as i16;
        }
    }
    0
}

pub(crate) fn align_object_to_mesh(
    mesh: &mandrake_tag::mesh::MeshTag,
    obj: &mut M3Object,
    mode: crate::physics::MeshHeightMode,
) {
    obj.pitch = mesh_slope_angle(mesh, obj.x, obj.y, mode, obj.facing, obj.col_radius);
    obj.roll = mesh_slope_angle(
        mesh,
        obj.x,
        obj.y,
        mode,
        obj.facing.wrapping_add(0x4000),
        obj.col_radius,
    );
}

pub(crate) fn build_cell_impassability_flags(
    mesh: &mandrake_tag::MeshTag,
    imp: u16,
    px: i32,
    py: i32,
) -> u8 {
    if imp == 0 {
        return 0;
    }
    const TABLE: [[(i32, i32, u8); 8]; 2] = [
        [
            (0, 0, 0),
            (0, 0, 1),
            (0, 0, 0),
            (0, 0, 0),
            (0, -1, 3),
            (-1, 0, 3),
            (0, 1, 2),
            (1, 0, 2),
        ],
        [
            (0, 0, 2),
            (0, 0, 3),
            (0, 0, 0),
            (0, 0, 0),
            (0, -1, 0),
            (-1, 0, 1),
            (0, 1, 1),
            (1, 0, 0),
        ],
    ];
    let w = i32::from(mesh.cell_width);
    let h = i32::from(mesh.cell_height);
    if w <= 0 || h <= 0 {
        return 0;
    }
    let raw_cx = px >> 9;
    let raw_cy = py >> 9;
    let cx = raw_cx.clamp(1, (w - 2).max(1));
    let cy = raw_cy.clamp(1, (h - 2).max(1));
    let par = ((raw_cx ^ raw_cy) & 1) as usize;
    let mut bits = 0u8;
    for k in [0usize, 1, 4, 5, 6, 7] {
        let (dx, dy, tri) = TABLE[par][k];
        let c = mesh_cell(mesh, cx + dx, cy + dy);
        let t = if (tri & 1) != 0 {
            c.flags & 0xf
        } else {
            (c.flags >> 4) & 0xf
        };
        if (imp & (1u16 << t)) != 0 {
            bits |= 1u8 << k;
        }
    }
    bits
}

pub(crate) fn move_monster_object(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
) -> u32 {
    let obj_idx = monsters[mi].object_index;
    monsters[mi].flags2 &= !0x1;
    if (objects[obj_idx].flags & 0x80_0000) != 0 {
        return 0;
    }
    let vx = i32::from(objects[obj_idx].vx);
    let vy = i32::from(objects[obj_idx].vy);
    if vx == 0 && vy == 0 {
        return 0;
    }

    let mesh = &data.mesh.mesh;
    let w = i32::from(mesh.cell_width);
    let h = i32::from(mesh.cell_height);
    let old_x = objects[obj_idx].x;
    let old_y = objects[obj_idx].y;
    let old_z = objects[obj_idx].z;
    let saved_hover = (old_z
        - crate::physics::get_mesh_height(
            mesh,
            old_x,
            old_y,
            crate::physics::MeshHeightMode::Surface,
        )) as i16;
    let mut new_x = old_x + vx;
    let mut new_y = old_y + vy;
    let mut move_flags = 0u32;

    if new_x < 0x3e0 {
        new_x = 0x3e0;
        move_flags |= MOVE_FLAG_BOUNDS;
    } else if new_x >= (w << 9) - 0x3e0 {
        new_x = (w << 9) - 0x3e1;
        move_flags |= MOVE_FLAG_BOUNDS;
    }
    if new_y < 0x3e0 {
        new_y = 0x3e0;
        move_flags |= MOVE_FLAG_BOUNDS;
    } else if new_y >= (h << 9) - 0x3e0 {
        new_y = (h << 9) - 0x3e1;
        move_flags |= MOVE_FLAG_BOUNDS;
    }

    let compute_ground_z = |x: i32, y: i32, obj: &M3Object| -> (i32, i32, bool) {
        let obj_def = obj.object_tag.and_then(|id| data.object_defs.get(&id));
        let phys =
            crate::physics::get_mesh_height(mesh, x, y, crate::physics::MeshHeightMode::Physical);
        let mut ground_z = phys;
        let mut has_media = false;
        let cell = mesh_cell(mesh, x >> 9, y >> 9);
        if (cell.flags & 0x1800) != 0 {
            let mz =
                crate::physics::get_mesh_height(mesh, x, y, crate::physics::MeshHeightMode::Media);
            if mz > ground_z {
                has_media = true;
                if (obj.flags & crate::physics::OBJ_FLAG_FLOATS) != 0 {
                    ground_z = mz;
                }
            }
        }
        let z =
            if obj_def.is_some_and(|d| (d.flags & crate::physics::OBJE_FLAG_FOLLOWS_GROUND) != 0) {
                let surf = crate::physics::get_mesh_height(
                    mesh,
                    x,
                    y,
                    crate::physics::MeshHeightMode::Surface,
                );
                if surf != crate::physics::MESH_HEIGHT_VOID {
                    surf + i32::from(saved_hover)
                } else {
                    old_z
                }
            } else {
                ground_z
            };
        (z, phys, has_media)
    };

    let (pre_z, _, _) = compute_ground_z(new_x, new_y, &objects[obj_idx]);
    let my_mons_def = data.monster_defs.get(&monsters[mi].monster_tag);
    let my_r = i32::from(objects[obj_idx].col_radius);
    let my_min_z = i32::from(objects[obj_idx].min_z);
    let my_max_z = i32::from(objects[obj_idx].max_z);
    let my_owner = objects[obj_idx].owner_object;
    let new_cx = new_x >> 9;
    let new_cy = new_y >> 9;
    let dx_cell = if (new_x & 0x1ff) < 0x100 { -1 } else { 1 };
    let dy_cell = if (new_y & 0x1ff) < 0x100 { -1 } else { 1 };

    let mut hit_x = new_x;
    let mut hit_y = new_y;
    let mut multi_hit = false;

    let use_grid = datum_ids
        .as_deref()
        .is_some_and(|d| d.object_grid.is_initialized());
    'cells: for d in 0..4 {
        let cx = new_cx + if (d & 1) != 0 { dx_cell } else { 0 };
        let cy = new_cy + if (d & 2) != 0 { dy_cell } else { 0 };
        let mut check_other = |other_idx: usize| -> bool {
            if other_idx == obj_idx || Some(other_idx) == my_owner {
                return false;
            }
            let other = &objects[other_idx];
            if (other.flags & crate::physics::OBJ_FLAG_COLLIDABLE) == 0
                || (other.flags & OBJ_FLAG_INACTIVE) != 0
            {
                return false;
            }
            let dx = new_x - other.x;
            let dy = new_y - other.y;
            let dz = other.z - pre_z;
            let mut r_sum = my_r + i32::from(other.col_radius) + 0x55;
            if other.owner_type == 1 && other.scenery_impassable {
                r_sum = 0;
            } else if other.owner_type == 2
                && let Some(other_mi) = other.owner_index
                && other_mi < monsters.len()
                && let (Some(md1), Some(md2)) = (
                    my_mons_def,
                    data.monster_defs.get(&monsters[other_mi].monster_tag),
                )
            {
                let h1 = md1.i16_at(0x82);
                let h2 = md2.i16_at(0x82);
                if (h1 > 0 && h2 == 0) || (h1 == 0 && h2 > 0) {
                    r_sum = 0;
                } else if ((md1.flags | md2.flags) & 0x40_0000) != 0
                    && md1.u16_at(0x1b6) != 5
                    && md2.u16_at(0x1b6) != 5
                    && (monsters[mi].flags2 & 0x4000) == 0
                    && (monsters[other_mi].flags2 & 0x4000) == 0
                    && monsters[other_mi].team == monsters[mi].team
                {
                    r_sum = i32::from(md1.i16_at(0x5a)) + i32::from(md2.i16_at(0x5a));
                }
            }
            if dx.abs() >= r_sum || dy.abs() >= r_sum {
                return false;
            }
            let z_lo = my_min_z - i32::from(other.max_z);
            let z_hi = my_max_z - i32::from(other.min_z);
            if dz <= z_lo || dz >= z_hi {
                return false;
            }
            let r2 = r_sum * r_sum;
            if dx * dx + dy * dy >= r2 {
                return false;
            }
            if other.owner_type == 2 {
                let ox = other.x - old_x;
                let oy = other.y - old_y;
                if ox * ox + oy * oy <= (r2 >> 6) {
                    return false;
                }
                if vx * ox + vy * oy <= 0 {
                    return false;
                }
            }
            if (move_flags & crate::physics::MOVE_FLAG_OBJECT) != 0 {
                move_flags |= crate::physics::MOVE_FLAG_MULTI_OBJECT;
                multi_hit = true;
                return true;
            }
            let angle = arctangent(dx, dy);
            let tidx = (((i32::from(angle) + 0x20) & 0xffff) >> 6) as usize;
            let t = trig_tables();
            hit_x = other.x + ((i32::from(t.cosine[tidx]) * r_sum) >> 14);
            hit_y = other.y + ((i32::from(t.sine[tidx]) * r_sum) >> 14);
            move_flags |= crate::physics::MOVE_FLAG_OBJECT | ((other_idx as u32) << 16);
            if ((other.flags | objects[obj_idx].flags) & 0x2000) != 0 {
                move_flags |= 0x40;
            }
            false
        };
        if use_grid {
            let grid = &datum_ids.as_deref().unwrap().object_grid;
            for other_idx in grid.iter_cell(cx, cy) {
                if check_other(other_idx) {
                    break 'cells;
                }
            }
            if !grid.oob_objects().is_empty() {
                for &other_idx in grid.oob_objects() {
                    if (objects[other_idx].x >> 9) == cx
                        && (objects[other_idx].y >> 9) == cy
                        && check_other(other_idx)
                    {
                        break 'cells;
                    }
                }
            }
        } else {
            let mut cell_objs: Vec<usize> = (0..objects.len())
                .filter(|&other_idx| {
                    if other_idx == obj_idx || Some(other_idx) == my_owner {
                        return false;
                    }
                    let other = &objects[other_idx];
                    (other.flags & crate::physics::OBJ_FLAG_COLLIDABLE) != 0
                        && (other.flags & OBJ_FLAG_INACTIVE) == 0
                        && (other.x >> 9) == cx
                        && (other.y >> 9) == cy
                })
                .collect();
            cell_objs.sort_unstable_by(|&a, &b| objects[b].cell_order.cmp(&objects[a].cell_order));
            for other_idx in cell_objs {
                if check_other(other_idx) {
                    break 'cells;
                }
            }
        }
    }

    if multi_hit {
        return move_flags;
    }

    let imp = my_mons_def.map_or(0, |d| d.impassable_mask());
    if imp != 0 {
        let old_cx = old_x >> 9;
        let old_cy = old_y >> 9;
        let mut new_cx = hit_x >> 9;
        let mut new_cy = hit_y >> 9;
        let cur_flags = monsters[mi].cell_impassability_flags;
        let mut parity = (new_cx ^ new_cy) & 1;

        if cur_flags != 0 {
            let blk_x = (new_cx < old_cx && (cur_flags & 0x20) != 0)
                || (new_cx > old_cx && (cur_flags & 0x80) != 0);
            let blk_y = (new_cy < old_cy && (cur_flags & 0x10) != 0)
                || (new_cy > old_cy && (cur_flags & 0x40) != 0);
            let allow_diag =
                blk_x && blk_y && (imp & (1u16 << get_mesh_terrain_type(mesh, hit_x, hit_y))) == 0;
            if !allow_diag {
                if blk_x {
                    hit_x = old_x;
                    new_cx = old_cx;
                    move_flags |= 0x10;
                    parity ^= 1;
                }
                if blk_y {
                    hit_y = old_y;
                    new_cy = old_cy;
                    move_flags |= 0x10;
                    parity ^= 1;
                }
            }
        }

        if new_cx == old_cx && new_cy == old_cy {
            if cur_flags != 0 {
                let fx = hit_x & 0x1ff;
                let fy = hit_y & 0x1ff;
                let ey = if parity != 0 { 0x1ff - fy } else { fy };
                let blocked_diag = if ey > fx {
                    (cur_flags & 0x1) != 0
                } else {
                    (cur_flags & 0x2) != 0
                };
                if blocked_diag {
                    let tri0_imp = (cur_flags & 0x1) != 0;
                    if parity == 0 {
                        let base_x = (hit_x & !0x1ff) + ey;
                        let base_y = (hit_y & !0x1ff) + ey;
                        if tri0_imp {
                            if (base_x & 0x1ff) < 0x100 {
                                hit_x = base_x + 1;
                                hit_y = base_y;
                            } else {
                                hit_x = base_x;
                                hit_y = base_y - 1;
                            }
                        } else if (base_x & 0x1ff) > 0x100 {
                            hit_x = base_x - 1;
                            hit_y = base_y;
                        } else {
                            hit_x = base_x;
                            hit_y = base_y + 1;
                        }
                    } else {
                        let base_x = (hit_x & !0x1ff) + ey;
                        let base_y = (hit_y & !0x1ff) - ey;
                        let diag_y = base_y + 0x1ff;
                        if tri0_imp {
                            if (base_x & 0x1ff) < 0x100 {
                                hit_x = base_x + 1;
                                hit_y = diag_y;
                            } else {
                                hit_x = base_x;
                                hit_y = base_y + 0x200;
                            }
                        } else if (base_x & 0x1ff) > 0x100 {
                            hit_x = base_x - 1;
                            hit_y = diag_y;
                        } else {
                            hit_x = base_x;
                            hit_y = base_y + 0x1fe;
                        }
                    }
                    move_flags |= 0x10;
                }
            }
        } else {
            let nf = build_cell_impassability_flags(mesh, imp, hit_x, hit_y);
            if (nf & 0x3) == 0x3
                || (nf & 0xf0) == 0xf0
                || (parity == 0 && ((nf & 0x91) == 0x91 || (nf & 0x62) == 0x62))
            {
                return move_flags | 0x10;
            }
        }

        let terrain = get_mesh_terrain_type(mesh, hit_x, hit_y);
        if (imp & (1u16 << terrain)) != 0 {
            return move_flags | 0x10;
        }
        if (move_flags & 0x10) != 0 && (move_flags & crate::physics::MOVE_FLAG_OBJECT) != 0 {
            return move_flags;
        }
    }

    let (new_z, phys, has_media) = compute_ground_z(hit_x, hit_y, &objects[obj_idx]);
    let mut new_obj_flags = crate::physics::OBJ_FLAG_ON_GROUND;
    let dst_cell = mesh_cell(mesh, hit_x >> 9, hit_y >> 9);
    if has_media && new_z < i32::from(dst_cell.media_height) {
        new_obj_flags = crate::physics::OBJ_FLAG_ON_GROUND | crate::physics::OBJ_FLAG_IN_MEDIA;
        if (objects[obj_idx].flags & crate::physics::OBJ_FLAG_IN_MEDIA) == 0 {
            move_flags |= crate::physics::MOVE_FLAG_ENTERED_MEDIA;
        }
        if new_z + i32::from(objects[obj_idx].max_z) < i32::from(dst_cell.media_height) {
            new_obj_flags |= crate::physics::OBJ_FLAG_SUBMERGED;
        }
    } else if (objects[obj_idx].flags & crate::physics::OBJ_FLAG_IN_MEDIA) != 0 {
        move_flags |= crate::physics::MOVE_FLAG_EXITED_MEDIA;
    }
    let cell_changed = (hit_x >> 9) != (old_x >> 9) || (hit_y >> 9) != (old_y >> 9);
    if cell_changed {
        let next_order = crate::setup::alloc_cell_order_opt(datum_ids.as_deref_mut(), objects);
        objects[obj_idx].cell_order = next_order;
        monsters[mi].cell_impassability_flags =
            build_cell_impassability_flags(mesh, imp, hit_x, hit_y);
    }
    if hit_x != old_x || hit_y != old_y || new_z != old_z {
        monsters[mi].flags2 |= 0x1;
        if my_mons_def.is_some_and(|d| (d.flags & 0x80_0000) != 0) {
            let mode = if (objects[obj_idx].flags & crate::physics::OBJ_FLAG_FLOATS) == 0 {
                crate::physics::MeshHeightMode::Physical
            } else {
                crate::physics::MeshHeightMode::Surface
            };
            align_object_to_mesh(mesh, &mut objects[obj_idx], mode);
        }
    }
    objects[obj_idx].x = hit_x;
    objects[obj_idx].y = hit_y;
    if cell_changed && let Some(d) = datum_ids {
        d.object_grid.update_object(objects, obj_idx);
    }
    objects[obj_idx].z = new_z;
    objects[obj_idx].height_above_mesh = (new_z - phys) as i16;
    objects[obj_idx].flags = (objects[obj_idx].flags & !0x1f0) | new_obj_flags;
    move_flags
}

pub(crate) fn drop_invalid_moving_target(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    if (monsters[mi].flags & (MONS_FLAG_CHASING | MONS_FLAG_HAS_TARGET))
        != (MONS_FLAG_CHASING | MONS_FLAG_HAS_TARGET)
    {
        return;
    }
    let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag) else {
        return;
    };
    let drop_target = match monsters[mi].target {
        Some(ti) => {
            let target_dead = (monsters[ti].flags & MONS_FLAG_INACTIVE) != 0 || !monsters[ti].alive;
            let target_flying = data
                .monster_defs
                .get(&monsters[ti].monster_tag)
                .is_some_and(|d| (d.flags & 0x8) != 0);
            let melee_only = mons_def.u16_at(0x1b6) == 0;
            target_dead || (melee_only && target_flying)
        }
        None => true,
    };
    if drop_target {
        monsters[mi].flags &= !0x19;
        set_monster_action(data, rng, objects, monsters, mi, ACTION_STANDING, 0);
    }
}

pub fn monster_moving(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    monster_moving_with_datum_ids(data, rng, objects, monsters, mi, None);
}

pub(crate) fn monster_moving_with_datum_ids(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    datum_ids: Option<&mut crate::setup::DatumIds>,
) {
    let obj_idx = monsters[mi].object_index;
    let mons_tag = monsters[mi].monster_tag;
    let Some(mons_def) = data.monster_defs.get(&mons_tag) else {
        return;
    };

    drop_invalid_moving_target(data, rng, objects, monsters, mi);

    let action = monsters[mi].action;
    let smooth = monsters[mi].sub_action == 0x16
        || (mons_def.flags & 0x1) != 0
        || objects[obj_idx].is_skeletal;

    if action == ACTION_MOVING && monsters[mi].dist_to_dest <= 0 {
        monsters[mi].flags |= MONS_FLAG_RECALC_PATH;
    }

    let mut recalc_angle = false;
    if monsters[mi].field_0f > 0 {
        monsters[mi].field_0f -= 1;
    } else {
        recalc_angle = true;
    }

    let frame_advanced = (objects[obj_idx].flags & 0x1) != 0;
    if !frame_advanced && !smooth {
        return;
    }

    let dx = monsters[mi].dest_x - objects[obj_idx].x;
    let dy = monsters[mi].dest_y - objects[obj_idx].y;

    if recalc_angle {
        if action == ACTION_MOVING && dx != 0 && dy != 0 {
            monsters[mi].desired_facing = arctangent(dx, dy);
        }
        monsters[mi].field_0f = 15;
    }

    let delta = angle_delta(objects[obj_idx].facing, monsters[mi].desired_facing);
    if delta != 0 || action != ACTION_MOVING {
        let mut turn_rate = i32::from(mons_def.u16_at(0x7c));
        if !smooth {
            turn_rate *= 1;
        }
        let abs_delta = delta.abs();
        let new_facing = if abs_delta > turn_rate {
            let f = if delta > 0 {
                objects[obj_idx].facing.wrapping_add(turn_rate as u16)
            } else {
                objects[obj_idx].facing.wrapping_sub(turn_rate as u16)
            };
            if abs_delta > 0x4000 && mons_def.u16_at(0x10) != 0xffff {
                set_monster_action(data, rng, objects, monsters, mi, ACTION_TURNING, 0);
            }
            f
        } else {
            let f = monsters[mi].desired_facing;
            if monsters[mi].action == ACTION_TURNING {
                set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
            }
            f
        };
        objects[obj_idx].facing = new_facing;
        if (mons_def.flags & 0x80_0000) != 0 {
            let mode = if (objects[obj_idx].flags & crate::physics::OBJ_FLAG_FLOATS) == 0 {
                crate::physics::MeshHeightMode::Physical
            } else {
                crate::physics::MeshHeightMode::Surface
            };
            align_object_to_mesh(&data.mesh.mesh, &mut objects[obj_idx], mode);
        }
    }

    if monsters[mi].action != ACTION_MOVING {
        return;
    }

    if (monsters[mi].flags & MONS_FLAG_AT_DEST) == 0 && monsters[mi].dist_to_dest <= 0 && delta != 0
    {
        objects[obj_idx].vx = 0;
        objects[obj_idx].vy = 0;
        objects[obj_idx].vz = 0;
        return;
    }

    let terrain = get_mesh_terrain_type(&data.mesh.mesh, objects[obj_idx].x, objects[obj_idx].y);
    let terrain_mult = i32::from(mons_def.u8_at(0x5c + terrain)) + 1;
    let mut speed_scaled = terrain_mult * i32::from(monsters[mi].movement_speed);
    if monsters[mi].sub_action == 0x15 && mons_def.u16_at(0x22) != 0xffff {
        speed_scaled *= 2;
    }
    let step_speed = speed_scaled >> 8;

    let close_enough = dx < 0x7fff
        && dx > -0x8000
        && dy < 0x7fff
        && dy > -0x8000
        && dx * dx + dy * dy < step_speed * step_speed;

    let move_flags = if close_enough {
        objects[obj_idx].vx = dx as i16;
        objects[obj_idx].vy = dy as i16;
        objects[obj_idx].vz = 0;
        let mf = move_monster_object(data, objects, monsters, mi, datum_ids);
        monsters[mi].dist_to_dest = 0;
        mf
    } else {
        let tidx = (((i32::from(objects[obj_idx].facing) + 0x20) & 0xffff) >> 6) as usize;
        let t = trig_tables();
        objects[obj_idx].vx = ((i32::from(t.cosine[tidx]) * step_speed) >> 14) as i16;
        objects[obj_idx].vy = ((i32::from(t.sine[tidx]) * step_speed) >> 14) as i16;
        objects[obj_idx].vz = 0;
        let mf = move_monster_object(data, objects, monsters, mi, datum_ids);
        monsters[mi].dist_to_dest = monsters[mi].dist_to_dest.wrapping_sub(step_speed as i16);
        mf
    };

    let mut pause_self = false;
    if (move_flags & crate::physics::MOVE_FLAG_OBJECT) != 0 {
        let other_obj_idx = (move_flags >> 16) as usize;
        let mut handled_kind = 0u32;
        if let Some(other_obj) = objects.get(other_obj_idx) {
            if other_obj.owner_type == 3 {
                handled_kind = 1;
            } else if other_obj.owner_type == 2
                && let Some(other_mi) = other_obj.owner_index
                && other_mi < monsters.len()
            {
                let my_class = mons_def.u16_at(0x1b6);
                let other_class = data
                    .monster_defs
                    .get(&monsters[other_mi].monster_tag)
                    .map_or(0, |d| d.u16_at(0x1b6));
                let allied = my_class != 5
                    && other_class != 5
                    && (monsters[mi].flags2 & 0x4000) == 0
                    && (monsters[other_mi].flags2 & 0x4000) == 0
                    && monsters[other_mi].team == monsters[mi].team;
                if allied && (monsters[mi].flags & 0x8) == 0 {
                    if monsters[other_mi].action == ACTION_MOVING
                        && (other_obj.flags & 0x80_0000) == 0
                    {
                        handled_kind = 1;
                        pause_self = true;
                    }
                } else {
                    let notice_flags = if (move_flags & crate::physics::MOVE_FLAG_MULTI_OBJECT) != 0
                    {
                        let raw_diff = objects[obj_idx]
                            .facing
                            .wrapping_sub(monsters[mi].desired_facing);
                        let abs_diff = if raw_diff >= 0x8000 {
                            0x10000 - u32::from(raw_diff)
                        } else {
                            u32::from(raw_diff)
                        };
                        if abs_diff < 0x2000 { 5u32 } else { 4u32 }
                    } else {
                        4u32
                    };
                    let has_target = (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0;
                    let same_target = has_target && monsters[mi].target == Some(other_mi);
                    let blocked_by_flags = (monsters[mi].flags2 & 0x100) != 0
                        || allied
                        || ((monsters[mi].flags & MONS_FLAG_MAP_ACTION_MOVE) != 0
                            && (notice_flags & 1) == 0);
                    let can_switch = if !has_target {
                        true
                    } else {
                        let old_target = monsters[mi].target;
                        let same_type = old_target.is_some_and(|ti| {
                            monsters[ti].monster_tag == monsters[other_mi].monster_tag
                        });
                        let ranged_soft_switch = my_class == 1
                            && (monsters[mi].flags2 & 0x20) != 0
                            && (monsters[mi].flags & 0x4) == 0;
                        let same_type_soft_switch = my_class != 1
                            && (monsters[mi].flags2 & 0x20) != 0
                            && (notice_flags & 4) != 0
                            && same_type;
                        if ranged_soft_switch || same_type_soft_switch {
                            true
                        } else {
                            let cur_targeting_me =
                                old_target.is_some_and(|ti| monsters[ti].target == Some(mi));
                            let retaliation = (monsters[mi].flags & 0x2000_0000) == 0
                                && ((monsters[mi].flags & 0x4) == 0
                                    || (notice_flags & 1) != 0
                                    || same_type)
                                && monsters[other_mi].target == Some(mi)
                                && !cur_targeting_me;
                            if !retaliation {
                                false
                            } else if (mons_def.flags & 0x200) == 0 {
                                true
                            } else if let Some(ot) = old_target {
                                let mo = &objects[obj_idx];
                                let oo = &objects[monsters[ot].object_index];
                                let no = &objects[monsters[other_mi].object_index];
                                let ang_old =
                                    angle_delta(mo.facing, arctangent(oo.x - mo.x, oo.y - mo.y))
                                        .abs();
                                let ang_new =
                                    angle_delta(mo.facing, arctangent(no.x - mo.x, no.y - mo.y))
                                        .abs();
                                ang_new < ang_old - 0x1000
                            } else {
                                false
                            }
                        }
                    };
                    let notice_new = !blocked_by_flags && can_switch;
                    let notice = same_target || notice_new;
                    handled_kind = u32::from(notice);
                    if notice {
                        if !same_target {
                            let retreat = match my_class {
                                4..=6 => true,
                                0 | 3 => other_class == 2,
                                2 => !has_target || (monsters[mi].flags & 0x0008_0000) != 0,
                                _ => false,
                            };
                            objects[obj_idx].flags &= !0x80_0000;
                            monsters[mi].target = Some(other_mi);
                            let mut fl = (monsters[mi].flags & 0xde2e_fe7f) | 0x0000_8029;
                            if retreat {
                                fl |= 0x0008_0000;
                            } else {
                                fl &= !0x0008_0000;
                            }
                            monsters[mi].flags = fl;
                            monsters[mi].flags2 &= 0xffff_7fdf;
                        }
                        monsters[mi].sub_action = 0;
                        if my_class != 1 {
                            set_monster_action(
                                data,
                                rng,
                                objects,
                                monsters,
                                mi,
                                ACTION_TURNING_TO_MOVE,
                                0,
                            );
                        }
                    }
                }
            }
        }
        if handled_kind == 0 {
            monsters[mi].blocked_ticks = monsters[mi].blocked_ticks.wrapping_add(1);
            if monsters[mi].blocked_ticks == 30 && (monsters[mi].flags & 0x8) == 0 {
                if objects[obj_idx].is_skeletal {
                    let st = mons_def.i16_at(0x16);
                    set_object_skan_animation(data, rng, &mut objects[obj_idx], st, 0x10000);
                }
                objects[obj_idx].flags |= 0x80_0000;
                monsters[mi].timer_b2 = 30;
                monsters[mi].blocked_ticks = 0;
                pause_self = true;
            }
        }
        if pause_self && (objects[obj_idx].flags & 0x80_0000) == 0 {
            if objects[obj_idx].is_skeletal {
                let st = mons_def.i16_at(0x16);
                set_object_skan_animation(data, rng, &mut objects[obj_idx], st, 0x10000);
            }
            objects[obj_idx].flags |= 0x80_0000;
            monsters[mi].timer_b2 = 10;
        }
    } else {
        monsters[mi].blocked_ticks = 0;
    }

    if !pause_self && (objects[obj_idx].flags & 0x80_0000) != 0 && monsters[mi].timer_b2 < 0 {
        if objects[obj_idx].is_skeletal {
            let st = mons_def.i16_at(0x0e);
            set_object_skan_animation(data, rng, &mut objects[obj_idx], st, 0x10000);
        }
        objects[obj_idx].flags &= !0x80_0000;
    }

    if (move_flags & MOVE_FLAG_BOUNDS) != 0 {
        objects[obj_idx].flags |= OBJ_FLAG_INACTIVE;
        monsters[mi].flags |= MONS_FLAG_INACTIVE;
        crate::projectiles::retarget_after_kill(data, rng, objects, monsters, mi, false);
    }
}

fn lead_target(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
    ti: usize,
) -> Option<(i32, i32)> {
    let mo = &objects[monsters[mi].object_index];
    let to = &objects[monsters[ti].object_index];
    let dx = to.x - mo.x;
    let dy = to.y - mo.y;
    let mut vx = i32::from(to.vx);
    let mut vy = i32::from(to.vy);
    if dx > 0x1e00 || dy > 0x1e00 {
        vx = 0;
        vy = 0;
    } else {
        let impassable = data
            .monster_defs
            .get(&monsters[ti].monster_tag)
            .map_or(0, |d| d.impassable_mask());
        let w = i32::from(data.mesh.mesh.cell_width);
        let h = i32::from(data.mesh.mesh.cell_height);
        let tcx = to.x >> 9;
        let tcy = to.y >> 9;
        let mut blocked = 0;
        for cy in (tcy - 2).clamp(0, h - 1)..=(tcy + 2).clamp(0, h - 1) {
            for cx in (tcx - 2).clamp(0, w - 1)..=(tcx + 2).clamp(0, w - 1) {
                let flags = mesh_cell(&data.mesh.mesh, cx, cy).flags;
                let mask = (1u16 << ((flags >> 4) & 0xf)) | (1u16 << (flags & 0xf));
                if (impassable & mask) != 0 {
                    blocked += 1;
                }
            }
        }
        if blocked >= 4 {
            vx = 0;
            vy = 0;
        }
    }
    if dx.abs() >= 0x2800 || dy.abs() >= 0x2800 {
        return None;
    }
    let bx = dx >> 3;
    let by = dy >> 3;
    let spd = i32::from(monsters[mi].movement_speed);
    let a = vx * vx + vy * vy - spd * spd;
    let b = 2 * vx * bx + 2 * vy * by;
    let disc = b
        .wrapping_mul(b)
        .wrapping_sub(4i32.wrapping_mul(a).wrapping_mul(bx * bx + by * by));
    if disc < 0 || a == 0 {
        return None;
    }
    let sq = isqrt(disc);
    let denom = 2 * a;
    let t1 = (sq - b) / denom;
    let t2 = (-b - sq) / denom;
    let t = if t1 < 0 || (t2 >= 0 && t2 < t1) {
        t2
    } else {
        t1
    };
    if t <= 0 {
        return None;
    }
    let ticks = (t << 3).min(0x12c);
    let max_x = (i32::from(data.mesh.mesh.cell_width) << 9) - 1;
    let max_y = (i32::from(data.mesh.mesh.cell_height) << 9) - 1;
    Some((
        (to.x + vx * ticks).clamp(0, max_x),
        (to.y + vy * ticks).clamp(0, max_y),
    ))
}

#[allow(clippy::too_many_arguments)]
fn apply_recalculated_move_path(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    goal: (i32, i32),
    map_actions: Option<&mut crate::map_actions::MapActionRuntime>,
    fire: Option<&crate::fire::FireState>,
    path_scratch: &mut crate::pathfinding::PathScratch,
) {
    let obj_idx = monsters[mi].object_index;
    let ox = objects[obj_idx].x;
    let oy = objects[obj_idx].y;
    let impassable = data
        .monster_defs
        .get(&monsters[mi].monster_tag)
        .map_or(0, |d| d.impassable_mask());
    let fire_vuln = objects[obj_idx]
        .object_tag
        .and_then(|t| data.object_defs.get(&t))
        .map_or(0, |d| d.effect_modifiers[4]);
    let path_result = crate::pathfinding::new_path_with_fire_and_scratch(
        &data.mesh.mesh,
        impassable,
        (ox, oy),
        goal,
        fire,
        fire_vuln,
        path_scratch,
    );
    monsters[mi].has_path = path_result.is_some();
    let raw_pt = path_result.map_or((ox, oy), |pr| pr.point);
    monsters[mi].path_dest_x = raw_pt.0;
    monsters[mi].path_dest_y = raw_pt.1;
    let object_grid = map_actions.as_deref().map(|ma| &ma.datum_ids.object_grid);
    let ((px, py), at_dest) = crate::pathfinding::adjust_destination_for_obstacles_with_grid(
        data,
        objects,
        monsters,
        mi,
        raw_pt,
        object_grid,
    );
    match at_dest {
        crate::pathfinding::AtDestChange::Clear => {
            monsters[mi].flags &= !MONS_FLAG_AT_DEST;
        }
        crate::pathfinding::AtDestChange::Set => {
            monsters[mi].flags |= MONS_FLAG_AT_DEST;
        }
        crate::pathfinding::AtDestChange::Keep => {}
    }
    let dist = distance_2d(ox, oy, px, py);
    monsters[mi].flags &= !0x4_0000;
    monsters[mi].dest_x = px;
    monsters[mi].dest_y = py;
    monsters[mi].dist_to_dest = dist.min(i32::from(i16::MAX)) as i16;
    monsters[mi].desired_facing = arctangent(px - ox, py - oy);
    if dist < 0x55 && (monsters[mi].flags & MONS_FLAG_AT_DEST) == 0 {
        monster_is_at_destination_with_ma(tick, data, rng, objects, monsters, mi, map_actions);
    } else {
        let sub = if (monsters[mi].flags2 & 0x400) != 0 {
            0x15
        } else if monsters[mi].action == ACTION_MOVING {
            monsters[mi].sub_action
        } else {
            0
        };
        set_monster_action(data, rng, objects, monsters, mi, ACTION_MOVING, sub);
    }
}

#[allow(clippy::too_many_arguments)]
fn recalculate_monster_path(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    map_actions: Option<&mut crate::map_actions::MapActionRuntime>,
    fire: Option<&crate::fire::FireState>,
    path_scratch: &mut crate::pathfinding::PathScratch,
) {
    let obj_idx = monsters[mi].object_index;
    monsters[mi].flags &= !MONS_FLAG_RECALC_PATH;

    if (monsters[mi].flags & MONS_FLAG_PICKUP_GOAL) != 0 {
        if let Some(tidx) = monsters[mi].pickup_object {
            let tgen = monsters[mi].pickup_object_gen;
            if monster_could_pick_up_object(data, objects, monsters, mi, tidx, tgen) != 0 {
                let goal = (objects[tidx].x, objects[tidx].y);
                apply_recalculated_move_path(
                    tick,
                    data,
                    rng,
                    objects,
                    monsters,
                    mi,
                    goal,
                    map_actions,
                    fire,
                    path_scratch,
                );
                return;
            }
        }
        monsters[mi].flags &= !MONS_FLAG_PICKUP_GOAL;
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
        return;
    }

    if (monsters[mi].flags2 & 0x30000) != 0 {
        let activate = (monsters[mi].flags2 & 0x10000) != 0;
        if let Some(tidx) = monsters[mi].pickup_object
            && objects.get(tidx).is_some_and(|o| {
                o.generation == monsters[mi].pickup_object_gen
                    && monster_can_activate_object(objects, tidx, activate)
            })
        {
            let goal = (objects[tidx].x, objects[tidx].y);
            apply_recalculated_move_path(
                tick,
                data,
                rng,
                objects,
                monsters,
                mi,
                goal,
                map_actions,
                fire,
                path_scratch,
            );
            return;
        }
        monsters[mi].flags2 &= !0x30000;
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
        return;
    }

    if (monsters[mi].flags & MONS_FLAG_CHASING) != 0 {
        let ox = objects[obj_idx].x;
        let oy = objects[obj_idx].y;
        let mut goal = (ox, oy);
        let mut range_status = 0i32;
        let mut target_approaching = false;
        let b2 = i32::from(monsters[mi].timer_b2);
        let led_target = if (monsters[mi].flags & MONS_FLAG_TEMP_DEST) != 0
            && let Some(pos) = monsters[mi].attack_target_pos
        {
            Some((None, pos[0], pos[1], i32::from(pos[2] as i16)))
        } else if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
            && let Some(ti) = monsters[mi].target
            && ti < monsters.len()
        {
            let to = &objects[monsters[ti].object_index];
            let (tx, ty, tz) = if b2 > 0 {
                (
                    to.x + i32::from(to.vx) * b2,
                    to.y + i32::from(to.vy) * b2,
                    (to.z - i32::from(to.min_z)) + i32::from(to.vz) * b2,
                )
            } else {
                (to.x, to.y, to.z - i32::from(to.min_z))
            };
            Some((Some(ti), tx, ty, tz))
        } else {
            None
        };
        let dist_led = led_target.map_or(0, |(_, tx, ty, _)| distance_2d(ox, oy, tx, ty));
        if dist_led < 0x800 {
            monsters[mi].flags |= 0x100;
        } else {
            monsters[mi].flags &= !0x100;
        }
        if (monsters[mi].flags & 0x8_0000) != 0 {
            let too_close = led_target.is_none_or(|(ti_opt, _, _, _)| {
                let Some(ti) = ti_opt else {
                    return true;
                };
                let min_r = data
                    .monster_defs
                    .get(&monsters[ti].monster_tag)
                    .map_or(0, |d| i32::from(d.i16_at(0x1f4)));
                dist_led < min_r
            });
            if too_close {
                range_status = i32::MIN;
            } else {
                monsters[mi].flags &= !0x10_0000;
                range_status = 0;
            }
        } else if let Some((ti_opt, tx, ty, tz)) = led_target
            && let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag)
        {
            let my_r = i32::from(objects[obj_idx].col_radius);
            let (tgt_monster, tgt_r, dist_unled, dz_unled) = if let Some(ti) = ti_opt {
                let to = &objects[monsters[ti].object_index];
                (
                    Some(&monsters[ti]),
                    i32::from(to.col_radius),
                    distance_2d(ox, oy, to.x, to.y),
                    objects[obj_idx].z - (to.z - i32::from(to.min_z)),
                )
            } else {
                (
                    None,
                    0,
                    distance_2d(ox, oy, tx, ty),
                    objects[obj_idx].z - tz,
                )
            };
            let dz_led = objects[obj_idx].z - tz;
            let datum_ids_ref = map_actions.as_deref().map(|ma| &ma.datum_ids);
            let atk = crate::combat::choose_attack_for_path_with_datum_ids(
                data,
                mons_def,
                &monsters[mi],
                tgt_monster,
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
                    monsters[mi].monster_tag,
                    atk_idx,
                    atk,
                );
                let (min_r, max_r) = crate::combat::attack_effective_range_with_proj(
                    data, atk, eff_proj, my_r, tgt_r, dist_led, dz_led,
                );
                if dist_led < min_r {
                    range_status = dist_led - min_r;
                } else if dist_led < max_r
                    || dist_led - i32::from(monsters[mi].movement_speed) * b2 < min_r
                {
                    monsters[mi].dest_x = ox;
                    monsters[mi].dest_y = oy;
                    range_status = 0;
                } else {
                    range_status = dist_led - max_r;
                }
            }
        }

        if let Some((ti_opt, tx, ty, _)) = led_target {
            if let Some(ti) = ti_opt {
                let to = &objects[monsters[ti].object_index];
                goal = lead_target(data, objects, monsters, mi, ti).unwrap_or((to.x, to.y));
                if monsters[ti].action == ACTION_MOVING
                    && angle_delta(monsters[ti].desired_facing, monsters[mi].desired_facing).abs()
                        >= 0x4000
                {
                    target_approaching = true;
                }
            } else {
                goal = (tx, ty);
            }
        }

        if range_status < 0 {
            if let Some((rx, ry, _)) = crate::map_actions::find_retreat_destination(
                mi,
                Some(goal),
                data,
                objects,
                monsters,
            ) {
                goal = (rx, ry);
            }
            monsters[mi].flags |= 0x10_0000;
            apply_recalculated_move_path(
                tick,
                data,
                rng,
                objects,
                monsters,
                mi,
                goal,
                map_actions,
                fire,
                path_scratch,
            );
            return;
        }

        if goal.0 != ox || goal.1 != oy {
            monsters[mi].desired_facing = arctangent(goal.0 - ox, goal.1 - oy);
        }
        if (monsters[mi].flags & 0x8_0000) != 0 {
            monsters[mi].flags &= 0xffe7_fde6;
            set_monster_action(data, rng, objects, monsters, mi, ACTION_TURNING, 0);
            return;
        }
        monsters[mi].flags &= 0xffe7_ffff;
        if let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag)
            && mons_def.monster_class() == 1
        {
            let hold_to_turn = (range_status == 0
                && ((monsters[mi].flags & 0x1_0000) == 0
                    || target_approaching
                    || (monsters[mi].flags & MONS_FLAG_IMMOVABLE) != 0))
                || (monsters[mi].flags & 0x4) == 0;
            if hold_to_turn {
                monsters[mi].flags &= 0xffe7_ffdf;
                set_monster_action(data, rng, objects, monsters, mi, ACTION_TURNING_TO_MOVE, 0);
                return;
            }
        }
        if (((monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0 && monsters[mi].target.is_some())
            || ((monsters[mi].flags & MONS_FLAG_TEMP_DEST) != 0
                && monsters[mi].attack_target_pos.is_some()))
            && monsters[mi].guard_pos.is_none()
            && (monsters[mi].flags & MONS_FLAG_IMMOVABLE) == 0
        {
            apply_recalculated_move_path(
                tick,
                data,
                rng,
                objects,
                monsters,
                mi,
                goal,
                map_actions,
                fire,
                path_scratch,
            );
            return;
        }
    }

    if monsters[mi].waypoint_count > 0 {
        let wp_idx = monsters[mi].waypoint_index.max(0) as usize;
        if let Some(&[wx, wy]) = monsters[mi].waypoints.get(wp_idx) {
            apply_recalculated_move_path(
                tick,
                data,
                rng,
                objects,
                monsters,
                mi,
                (wx, wy),
                map_actions,
                fire,
                path_scratch,
            );
            return;
        }
    }

    if (monsters[mi].flags & MONS_FLAG_FACE_GOAL) != 0 {
        monsters[mi].flags &= !MONS_FLAG_FACE_GOAL;
        monsters[mi].desired_facing = monsters[mi].goal_facing;
        set_monster_action(data, rng, objects, monsters, mi, ACTION_TURNING, 0);
    }
}

const SITE_MONS_CONFUSED: u32 = 97;

fn monster_confused(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    datum_ids: Option<&crate::setup::DatumIds>,
) {
    let obj_idx = monsters[mi].object_index;
    if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0 {
        monsters[mi].flags2 &= 0xffff_7ddf;
        monsters[mi].flags = (monsters[mi].flags & 0xde7e_ffe0) | 0x8000;
        monsters[mi].special_requested = false;
        monsters[mi].target = None;
    }
    let mut do_move = true;
    if (rng.draw(SITE_MONS_CONFUSED) & 1) != 0
        && let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag)
    {
        for (atk_idx, atk) in mons_def.attacks.iter().enumerate() {
            if let Some(proj_tag) = crate::setup::effective_attack_projectile_opt(
                datum_ids,
                monsters[mi].monster_tag,
                atk_idx,
                atk,
            ) && data
                .proj_defs
                .get(&proj_tag)
                .is_some_and(|p| (p.tag.flags & 0x2000) != 0)
            {
                do_move = false;
                break;
            }
        }
    }
    let angle_roll = rng.draw(SITE_MONS_CONFUSED);
    let tidx = (((i32::from(angle_roll) + 0x20) & 0xffff) >> 6) as usize;
    let t = mandrake_math::engine::trig_tables();
    let x = ((i32::from(t.cosine[tidx]) << 9) >> 14) + objects[obj_idx].x;
    let y = ((i32::from(t.sine[tidx]) << 9) >> 14) + objects[obj_idx].y;
    let z = crate::physics::get_mesh_height(
        &data.mesh.mesh,
        x,
        y,
        crate::physics::MeshHeightMode::Physical,
    );
    if !do_move {
        if (monsters[mi].flags2 & 0x8000) == 0 {
            let cur_fl = monsters[mi].flags;
            objects[obj_idx].flags &= !0x0080_0000;
            monsters[mi].attack_target_pos = Some([x, y, z]);
            monsters[mi].guard_pos = None;
            monsters[mi].special_requested = false;
            monsters[mi].flags = (cur_fl & 0x7f06_bf77) | 0x8037;
            monsters[mi].flags2 &= 0xfffc_f9ff;
            monsters[mi].waypoint_count = 0;
        }
        return;
    }
    let desired_facing = rng.draw(SITE_MONS_CONFUSED);
    monsters[mi].waypoints = vec![[x, y]];
    monsters[mi].waypoint_count = 1;
    monsters[mi].waypoint_index = 0;
    monsters[mi].desired_facing = desired_facing;
    monsters[mi].flags = (monsters[mi].flags | MONS_FLAG_RECALC_PATH)
        & !(MONS_FLAG_AT_DEST | MONS_FLAG_MAP_ACTION_MOVE);
}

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
