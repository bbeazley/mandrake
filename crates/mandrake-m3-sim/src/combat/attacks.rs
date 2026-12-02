use mandrake_common::FourCC;
use mandrake_math::engine::trig_tables;

use crate::ctx::M3SimCtx;
use crate::data::{
    ATTACK_FLAG_FIXED_PITCH, ATTACK_FLAG_INDIRECT, ATTACK_FLAG_LOBBED, ATTACK_FLAG_MISSILE,
    ATTACK_FLAG_NOT_VS_GIANT, ATTACK_FLAG_ONLY_VS_GIANT, ATTACK_FLAG_USES_AMMO,
    ATTACK_FLAG3C_NOT_VS_GROUND, ATTACK_FLAG3C_ONLY_VS_GROUND, M3Data, MONS_DEF_FLAG_GIANT,
    MonsterAttackDef, MonsterDef, PROJ_FLAG_DETONATES_AT_CREATION,
    PROJ_FLAG_DETONATES_WITHOUT_TARGET, PROJ_FLAG_LIGHTNING, PROJ_FLAG_MARK_TARGET,
    PROJ_FLAG_SNAP_TO_TARGET,
};
use crate::monsters::{
    ACTION_ATTACKING, ACTION_FLINCHING, ACTION_TURNING, ACTION_TURNING_TO_ATTACK,
    ACTION_TURNING_TO_MOVE, MONS_FLAG_HAS_TARGET, MONS_FLAG_INACTIVE, angle_delta, distance_2d,
    set_monster_action, set_most_appropriate_monster_action,
};
use crate::physics::{
    MeshHeightMode, OBJ_FLAG_INACTIVE, OBJE_FLAG_FOLLOWS_GROUND, get_mesh_height,
    m3_arctangent as arctangent,
};
use crate::projectiles::ProjectileSpawn;
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};

use super::ballistics::*;
use super::*;

pub fn adjust_range_for_elevation(dz: i32, vel: i16, min_r: i32, max_r: i32) -> i32 {
    let v = i32::from(vel);
    if v == 0 {
        return max_r;
    }
    let delta = ((0x00cc_0000i32 / v).wrapping_mul(dz)) >> 16;
    max_r.wrapping_add(delta).max(min_r)
}

pub fn attack_effective_range_with_dz(
    data: &M3Data,
    atk: &MonsterAttackDef,
    my_col_radius: i32,
    target_col_radius: i32,
    dist: i32,
    dz: i32,
) -> (i32, i32) {
    attack_effective_range_with_proj(
        data,
        atk,
        atk.projectile,
        my_col_radius,
        target_col_radius,
        dist,
        dz,
    )
}

pub fn attack_effective_range_with_proj(
    data: &M3Data,
    atk: &MonsterAttackDef,
    proj_tag: Option<FourCC>,
    my_col_radius: i32,
    target_col_radius: i32,
    dist: i32,
    dz: i32,
) -> (i32, i32) {
    let mut min_r = i32::from(atk.min_range).max(0);
    let mut max_r = i32::from(atk.max_range);
    if max_r <= 0 {
        max_r = my_col_radius + target_col_radius + 0x180;
    }
    if let Some(proj_tag) = proj_tag
        && let Some(proj_def) = data.proj_defs.get(&proj_tag)
        && (proj_def.tag.flags & 0x0100_2000) == 0
    {
        let follows_ground = proj_def
            .tag
            .object_tag
            .and_then(|id| data.object_defs.get(&id))
            .is_some_and(|d| (d.flags & OBJE_FLAG_FOLLOWS_GROUND) != 0);
        let vel = atk.velocity.wrapping_add(atk.velocity_delta);
        if !follows_ground && vel != 0 {
            max_r = adjust_range_for_elevation(dz, vel, min_r, max_r);
            if (atk.flags & 0x8000) != 0 && dz < -0x300 && dist < 0x800 {
                min_r = 0;
            }
        }
    }
    (min_r, max_r)
}

pub fn attack_effective_range(
    _data: &M3Data,
    atk: &MonsterAttackDef,
    my_col_radius: i32,
    target_col_radius: i32,
) -> (i32, i32) {
    let min_r = i32::from(atk.min_range).max(0);
    let mut max_r = i32::from(atk.max_range);
    if max_r <= 0 {
        max_r = my_col_radius + target_col_radius + 0x180;
    }
    (min_r, max_r)
}

pub(super) fn attack_target_profile(
    data: &M3Data,
    monster: &M3Monster,
    target_monster: Option<&M3Monster>,
) -> (bool, bool, bool) {
    if (monster.flags & MONS_FLAG_HAS_TARGET) == 0 {
        return (false, false, false);
    }
    let Some(tgt) = target_monster else {
        return (false, false, false);
    };
    let target_def = data.monster_defs.get(&tgt.monster_tag);
    let target_size = target_def.map_or(0, |d| d.u16_at(0x82));
    let target_is_ground = target_size == 0;
    let target_is_giant =
        target_size == 2 || target_def.is_some_and(|d| (d.flags & MONS_DEF_FLAG_GIANT) != 0);
    let target_is_confused = (tgt.flags2 & 0x100) != 0;
    (target_is_giant, target_is_ground, target_is_confused)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn attack_allowed_for_target(
    data: &M3Data,
    atk_idx: usize,
    atk: &MonsterAttackDef,
    monster: &M3Monster,
    target_is_giant: bool,
    target_is_ground: bool,
    target_is_confused: bool,
    datum_ids: Option<&crate::setup::DatumIds>,
) -> bool {
    if (atk.flags & ATTACK_FLAG_USES_AMMO) != 0 && monster.ammo_remaining < 1 {
        return false;
    }
    if (atk.flags & 0x20) != 0 && monster.carried_object.is_none() {
        return false;
    }
    let eff_proj =
        crate::setup::effective_attack_projectile_opt(datum_ids, monster.monster_tag, atk_idx, atk);
    if (monster.flags & 0x11) == 0x11 {
        let proj_blocked = eff_proj
            .and_then(|tag| data.proj_defs.get(&tag))
            .is_some_and(|p| (p.tag.flags & 0x2000_2000) == 0x2000_2000);
        if (atk.flags & 0x40) != 0 || proj_blocked {
            return false;
        }
    }
    if target_is_confused
        && eff_proj
            .and_then(|tag| data.proj_defs.get(&tag))
            .is_some_and(|p| (p.damage().flags & 0x8000) != 0)
    {
        return false;
    }
    if (atk.flags & ATTACK_FLAG_ONLY_VS_GIANT) != 0 {
        if !target_is_giant || (atk.flags & ATTACK_FLAG_NOT_VS_GIANT) != 0 {
            return false;
        }
    } else if (atk.flags & ATTACK_FLAG_NOT_VS_GIANT) != 0 && target_is_giant {
        return false;
    }
    if (atk.flags_3c & ATTACK_FLAG3C_ONLY_VS_GROUND) != 0 {
        if !target_is_ground || (atk.flags_3c & ATTACK_FLAG3C_NOT_VS_GROUND) != 0 {
            return false;
        }
    } else if (atk.flags_3c & ATTACK_FLAG3C_NOT_VS_GROUND) != 0 && target_is_ground {
        return false;
    }
    true
}

pub fn choose_attack_with_dz(
    data: &M3Data,
    mons_def: &MonsterDef,
    monster: &M3Monster,
    dist: i32,
    dz: i32,
    my_col_radius: i32,
    target_col_radius: i32,
) -> Option<usize> {
    choose_attack_with_dz_and_retreat(
        data,
        mons_def,
        monster,
        None,
        dist,
        dz,
        my_col_radius,
        target_col_radius,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn choose_attack_with_dz_and_retreat(
    data: &M3Data,
    mons_def: &MonsterDef,
    monster: &M3Monster,
    target_monster: Option<&M3Monster>,
    mut dist: i32,
    dz: i32,
    my_col_radius: i32,
    target_col_radius: i32,
    retreat_speed: Option<u16>,
    datum_ids: Option<&crate::setup::DatumIds>,
) -> Option<usize> {
    let want_special = monster.special_requested || (monster.flags & 0x0080_0000) != 0;
    let my_class = mons_def.monster_class();
    let (target_is_giant, target_is_ground, target_is_confused) =
        attack_target_profile(data, monster, target_monster);

    for (idx, atk) in mons_def.attacks.iter().enumerate() {
        if !atk.is_valid() {
            continue;
        }
        if atk.mana_cost > 0 && monster.mana < atk.mana_cost {
            continue;
        }
        if !attack_allowed_for_target(
            data,
            idx,
            atk,
            monster,
            target_is_giant,
            target_is_ground,
            target_is_confused,
            datum_ids,
        ) {
            continue;
        }
        if !atk.is_special()
            && !want_special
            && (atk.flags & ATTACK_FLAG_MISSILE) == 0
            && my_class == 1
            && (monster.flags & 0x0020_0000) == 0
        {
            continue;
        }
        let eff_proj =
            crate::setup::effective_attack_projectile_opt(datum_ids, monster.monster_tag, idx, atk);
        let (min_r, max_r) = attack_effective_range_with_proj(
            data,
            atk,
            eff_proj,
            my_col_radius,
            target_col_radius,
            dist,
            dz,
        );
        if let Some(speed) = retreat_speed
            && (monster.flags & 0x10_0000) != 0
        {
            let turn_speed = i32::from(mons_def.u16_at(0x7c));
            if turn_speed != 0 {
                let ticks = (0x8000 / turn_speed) + 0x2d;
                let margin = i32::from(ticks.wrapping_mul(i32::from(speed)) as i16);
                dist = dist.wrapping_sub(margin);
            }
        }
        let in_range = dist >= min_r && dist <= max_r;
        if want_special != atk.is_special() {
            continue;
        }
        if in_range {
            return Some(idx);
        }
    }

    None
}

#[allow(clippy::too_many_arguments)]
pub fn choose_attack_for_path(
    data: &M3Data,
    mons_def: &MonsterDef,
    monster: &M3Monster,
    target_monster: Option<&M3Monster>,
    dist: i32,
    dz: i32,
    my_col_radius: i32,
    target_col_radius: i32,
) -> Option<usize> {
    choose_attack_for_path_with_datum_ids(
        data,
        mons_def,
        monster,
        target_monster,
        dist,
        dz,
        my_col_radius,
        target_col_radius,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn choose_attack_for_path_with_datum_ids(
    data: &M3Data,
    mons_def: &MonsterDef,
    monster: &M3Monster,
    target_monster: Option<&M3Monster>,
    dist: i32,
    dz: i32,
    my_col_radius: i32,
    target_col_radius: i32,
    datum_ids: Option<&crate::setup::DatumIds>,
) -> Option<usize> {
    let want_special = monster.special_requested || (monster.flags & 0x0080_0000) != 0;
    let my_class = mons_def.monster_class();
    let (target_is_giant, target_is_ground, target_is_confused) =
        attack_target_profile(data, monster, target_monster);
    let mut best: Option<(usize, u8)> = None;

    for (idx, atk) in mons_def.attacks.iter().enumerate() {
        if !atk.is_valid() {
            continue;
        }
        if atk.mana_cost > 0 && monster.mana < atk.mana_cost {
            continue;
        }
        if !attack_allowed_for_target(
            data,
            idx,
            atk,
            monster,
            target_is_giant,
            target_is_ground,
            target_is_confused,
            datum_ids,
        ) {
            continue;
        }
        if want_special != atk.is_special() {
            continue;
        }
        if !atk.is_special() && (atk.flags & ATTACK_FLAG_MISSILE) == 0 {
            if my_class == 1 && (monster.flags & 0x0020_0000) == 0 {
                continue;
            }
            if my_class == 0 && (monster.flags & 0x0020_0000) != 0 {
                continue;
            }
        }
        let eff_proj =
            crate::setup::effective_attack_projectile_opt(datum_ids, monster.monster_tag, idx, atk);
        let (min_r, max_r) = attack_effective_range_with_proj(
            data,
            atk,
            eff_proj,
            my_col_radius,
            target_col_radius,
            dist,
            dz,
        );
        let oob = if dist < min_r {
            1u8
        } else if dist > max_r {
            2u8
        } else {
            0u8
        };
        if let Some((_, best_oob)) = best
            && (oob & 1) != 0
            && (best_oob & 2) != 0
        {
            continue;
        }
        best = Some((idx, oob));
        if oob == 0 {
            break;
        }
    }

    best.map(|(idx, _)| idx)
}

pub fn choose_attack(
    data: &M3Data,
    mons_def: &MonsterDef,
    monster: &M3Monster,
    dist: i32,
    my_col_radius: i32,
    target_col_radius: i32,
) -> Option<usize> {
    choose_attack_with_dz(
        data,
        mons_def,
        monster,
        dist,
        0,
        my_col_radius,
        target_col_radius,
    )
}

pub fn max_attack_range(
    data: &M3Data,
    mons_def: &MonsterDef,
    my_col_radius: i32,
    target_col_radius: i32,
    want_special: bool,
) -> i32 {
    let mut best = 0i32;
    for atk in &mons_def.attacks {
        if !atk.is_valid() {
            continue;
        }
        if want_special && !atk.is_special() {
            continue;
        }
        if !want_special && atk.is_special() {
            continue;
        }
        let (_, max_r) = attack_effective_range(data, atk, my_col_radius, target_col_radius);
        best = best.max(max_r);
    }
    if best == 0 {
        my_col_radius + target_col_radius + 0x180
    } else {
        best
    }
}

pub fn has_any_attack(mons_def: &MonsterDef) -> bool {
    mons_def.attacks.iter().any(MonsterAttackDef::is_valid)
}

pub(super) fn target_position(
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
    aim_at_feet: bool,
    lead_ticks: i32,
) -> Option<([i32; 3], i32, Option<usize>)> {
    if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
        && let Some(ti) = monsters[mi].target
        && ti < monsters.len()
        && monsters[ti].alive
        && (monsters[ti].flags & MONS_FLAG_INACTIVE) == 0
    {
        let to = &objects[monsters[ti].object_index];
        let mut x = to.x;
        let mut y = to.y;
        let mut target_z = if aim_at_feet {
            to.z - i32::from(to.min_z)
        } else {
            to.z + ((i32::from(to.max_z) - i32::from(to.min_z)) * 3) / 4
        };
        if lead_ticks > 0 {
            x = x.wrapping_add(i32::from(to.vx).wrapping_mul(lead_ticks));
            y = y.wrapping_add(i32::from(to.vy).wrapping_mul(lead_ticks));
            target_z = target_z.wrapping_add(i32::from(to.vz).wrapping_mul(lead_ticks));
        }
        return Some(([x, y, target_z], i32::from(to.col_radius), Some(ti)));
    }
    if let Some(pos) = monsters[mi].attack_target_pos {
        return Some((pos, 0, None));
    }
    None
}

pub(super) fn attack_lead_ticks(monsters: &[M3Monster], mi: usize, atk: &MonsterAttackDef) -> i32 {
    if (atk.flags & 0x8) == 0 {
        return 0;
    }
    if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
        && !monsters[mi]
            .target
            .is_some_and(|ti| ti < monsters.len() && (monsters[ti].flags2 & 0x1) != 0)
    {
        return 0;
    }
    i32::from(monsters[mi].attack_flight_time)
}

pub fn get_monster_experience(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
) -> i32 {
    let m = &monsters[mi];
    let Some(mons_def) = data.monster_defs.get(&m.monster_tag) else {
        return 0;
    };
    let kills = i32::from(m.experience as i8);
    let kills_per_vet = i32::from(mons_def.i16_at(0x220));
    let mut exp = if kills_per_vet != 0 {
        (kills * 5) / kills_per_vet
    } else {
        0
    };
    let my_obj = &objects[m.object_index];
    if (mons_def.flags & 0x20) != 0 {
        exp += (i32::from(my_obj.max_vitality) - i32::from(my_obj.vitality)) >> 8;
    }
    if mons_def.u16_at(0x222) == 0 {
        let mw = i32::from(data.mesh.mesh.cell_width);
        let mh = i32::from(data.mesh.mesh.cell_height);
        let min_cx = ((my_obj.x - 0x1000) >> 9).max(0);
        let max_cx = ((my_obj.x + 0x11ff) >> 9).min(mw);
        let min_cy = ((my_obj.y - 0x1000) >> 9).max(0);
        let max_cy = ((my_obj.y + 0x11ff) >> 9).min(mh);
        let mut best_bonus = 0i32;
        if min_cx < max_cx && min_cy < max_cy {
            for (oi, other) in monsters.iter().enumerate() {
                if oi == mi || !other.alive || (other.flags & MONS_FLAG_INACTIVE) != 0 {
                    continue;
                }
                if other.team != m.team {
                    continue;
                }
                let oo = &objects[other.object_index];
                if (oo.flags & OBJ_FLAG_INACTIVE) != 0 {
                    continue;
                }
                let ocx = oo.x >> 9;
                let ocy = oo.y >> 9;
                if ocx < min_cx || ocx >= max_cx || ocy < min_cy || ocy >= max_cy {
                    continue;
                }
                let Some(other_def) = data.monster_defs.get(&other.monster_tag) else {
                    continue;
                };
                let bonus = i32::from(other_def.i16_at(0x222));
                if bonus <= best_bonus {
                    continue;
                }
                let rad = i32::from(other_def.i16_at(0x224));
                let dx = oo.x.wrapping_sub(my_obj.x);
                let dy = oo.y.wrapping_sub(my_obj.y);
                if dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy)) < rad.wrapping_mul(rad) {
                    best_bonus = bonus;
                }
            }
        }
        exp += best_bonus;
    }
    exp.min(5)
}

pub(super) fn eval_skeletal_bone_local(
    data: &M3Data,
    obj: &M3Object,
    anim_idx: usize,
    frame_idx: usize,
    mut bone_idx: i32,
) -> Option<[i32; 3]> {
    let skmd_id = obj.skmd_tag?;
    let skmd = data.skmd_defs.get(&skmd_id)?;
    let skan_id = skmd.skan_tag?;
    let skan = data.skan_defs.get(&skan_id)?;
    let anim = skan.animations.get(anim_idx)?;
    let frame = anim.frames.get(frame_idx)?;

    let part_scale = skmd
        .part_scales
        .get(usize::from(obj.skmd_part))
        .copied()
        .unwrap_or(1.0);
    let pos_scale = part_scale * 2.0f32.powi(-i32::from(anim.pos_shift));
    const QUAT_SCALE: f32 = 1.0 / 32767.0;

    let mut px = 0.0f32;
    let mut py = 0.0f32;
    let mut pz = 0.0f32;

    let max_steps = skan.bones.len().min(256);
    let mut steps = 0usize;
    while bone_idx >= 0 && steps < max_steps {
        steps += 1;
        let bi = bone_idx as usize;
        let Some(pose) = frame.bones.get(bi) else {
            break;
        };
        let qx = f32::from(pose.rotation[0]) * QUAT_SCALE;
        let qy = f32::from(pose.rotation[1]) * QUAT_SCALE;
        let qz = f32::from(pose.rotation[2]) * QUAT_SCALE;
        let qw = f32::from(pose.rotation[3]) * QUAT_SCALE;

        let x2 = qx + qx;
        let y2 = qy + qy;
        let z2 = qz + qz;
        let xx = qx * x2;
        let xy = qx * y2;
        let xz = qx * z2;
        let yy = qy * y2;
        let yz = qy * z2;
        let zz = qz * z2;
        let wx = qw * x2;
        let wy = qw * y2;
        let wz = qw * z2;

        let m00 = 1.0 - (yy + zz);
        let m01 = xy - wz;
        let m02 = xz + wy;
        let m10 = xy + wz;
        let m11 = 1.0 - (xx + zz);
        let m12 = yz - wx;
        let m20 = xz - wy;
        let m21 = yz + wx;
        let m22 = 1.0 - (xx + yy);

        let tx = f32::from(pose.position[0]) * pos_scale;
        let ty = f32::from(pose.position[1]) * pos_scale;
        let tz = f32::from(pose.position[2]) * pos_scale;

        let nx = m00 * px + m01 * py + m02 * pz + tx;
        let ny = m10 * px + m11 * py + m12 * pz + ty;
        let nz = m20 * px + m21 * py + m22 * pz + tz;
        px = nx;
        py = ny;
        pz = nz;

        bone_idx = skan.bones.get(bi).map_or(-1, |b| b.parent_index);
    }

    Some([
        (px * 512.0) as i32,
        (py * 512.0) as i32,
        (pz * 512.0) as i32,
    ])
}

fn eval_skeletal_origin_local(
    data: &M3Data,
    obj: &M3Object,
    anim_override: Option<u16>,
) -> Option<[i32; 3]> {
    let skmd_id = obj.skmd_tag?;
    let skmd = data.skmd_defs.get(&skmd_id)?;
    let skan_id = skmd.skan_tag?;
    let skan = data.skan_defs.get(&skan_id)?;
    let anim_idx = usize::from(anim_override.or(obj.current_anim)?);
    let anim = skan.animations.get(anim_idx)?;
    if anim.frames.is_empty() {
        return None;
    }

    let frame_idx = anim
        .frames
        .iter()
        .position(|f| f.header_words[2] != 0xffff && (f.header_words[2] & 0x0800) != 0)
        .unwrap_or(anim.frames.len() / 2);
    let bone_idx = i32::from(anim.frames[frame_idx].header_words[2] & 0x7ff);
    eval_skeletal_bone_local(data, obj, anim_idx, frame_idx, bone_idx)
}

fn transform_local_bone_to_world(obj: &M3Object, local: [i32; 3], yaw: u16) -> [i32; 3] {
    let s = i32::from(obj.scale);
    let mut lx = (local[0].wrapping_mul(s)) >> 8;
    let ly = (local[1].wrapping_mul(s)) >> 8;
    let mut lz = (local[2].wrapping_mul(s)) >> 8;
    if (obj.flags & 0x20000) != 0 {
        lx = -lx;
    }
    if (obj.flags & 0x40000) != 0 {
        lz = -lz;
    }
    let m = crate::physics::object_rotation_matrix(yaw, obj.pitch, obj.roll);
    let wx = obj.x + ((i32::from(m[0]) * lx + i32::from(m[1]) * ly + i32::from(m[2]) * lz) >> 14);
    let wy = obj.y + ((i32::from(m[3]) * lx + i32::from(m[4]) * ly + i32::from(m[5]) * lz) >> 14);
    let wz = obj.z + ((i32::from(m[6]) * lx + i32::from(m[7]) * ly + i32::from(m[8]) * lz) >> 14);
    [wx, wy, wz]
}

pub fn eval_skeletal_bone_world_position(
    data: &M3Data,
    obj: &M3Object,
    anim_idx: u16,
    frame_idx: usize,
    bone_idx: i32,
) -> [i32; 3] {
    if !obj.is_skeletal {
        return [obj.x, obj.y, obj.z];
    }
    let Some(mut local) =
        eval_skeletal_bone_local(data, obj, usize::from(anim_idx), frame_idx, bone_idx)
    else {
        return [obj.x, obj.y, obj.z];
    };
    if let Some(prev_anim) = obj.prev_anim
        && obj.prev_frame >= 0
        && obj.blend_weight > 0.0
        && obj.blend_weight < 1.0
        && let Some(prev_local) = eval_skeletal_bone_local(
            data,
            obj,
            usize::from(prev_anim),
            obj.prev_frame as usize,
            bone_idx,
        )
    {
        for i in 0..3 {
            let cur = local[i] as f32;
            let diff = (prev_local[i] - local[i]) as f32;
            local[i] = (cur + diff * obj.blend_weight) as i32;
        }
    }
    transform_local_bone_to_world(obj, local, obj.facing)
}

pub(super) fn get_object_projectile_launch_position(
    data: &M3Data,
    obj: &M3Object,
    anim_override: Option<u16>,
    yaw: u16,
) -> [i32; 3] {
    if !obj.is_skeletal {
        return [obj.x, obj.y, obj.z];
    }
    let Some(local) = eval_skeletal_origin_local(data, obj, anim_override) else {
        return [obj.x, obj.y, obj.z];
    };
    transform_local_bone_to_world(obj, local, yaw)
}

pub(super) fn fire_monster_attack_ctx(ctx: &mut M3SimCtx<'_>, mi: usize) {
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
    let datum_ids = &mut ctx.datum_ids;
    let mesh_effects = &mut ctx.mesh_effects;
    let atk_idx = monsters[mi].attack_index;
    if !(0..4).contains(&atk_idx) {
        return;
    }
    let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag) else {
        return;
    };
    let atk = mons_def.attacks[atk_idx as usize];
    let proj_tag = if (atk.flags & 0x20) != 0 {
        if let Some(tag) = monsters[mi]
            .carried_object
            .and_then(|coi| objects.get(coi))
            .and_then(|o| o.dormant_proj_tag)
        {
            if let Some(d) = datum_ids.as_deref_mut() {
                d.set_carried_attack_projectile(monsters[mi].monster_tag, atk_idx as usize, tag);
            }
            Some(tag)
        } else {
            crate::setup::effective_attack_projectile_opt(
                datum_ids.as_deref(),
                monsters[mi].monster_tag,
                atk_idx as usize,
                &atk,
            )
        }
    } else {
        atk.projectile
    };
    let Some(proj_tag) = proj_tag else {
        return;
    };
    let Some(proj_def) = data.proj_defs.get(&proj_tag) else {
        return;
    };

    let self_target = (atk.flags & 0x40) != 0
        || ((monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0 && monsters[mi].target == Some(mi));
    if (monsters[mi].flags2 & 4) != 0 {
        decloak_monster(objects, monsters, mi);
    }
    if self_target {
        monsters[mi].flags &= !0x8000;
    }

    let obj_idx = monsters[mi].object_index;
    if objects[obj_idx].is_skeletal {
        let _ = rng.draw(crate::projectiles::SITE_SKAN_ANIM);
    }

    let ox = objects[obj_idx].x;
    let oy = objects[obj_idx].y;
    let oz = objects[obj_idx].z;
    let facing = objects[obj_idx].facing;
    let my_team = monsters[mi].team;

    let lead_ticks = attack_lead_ticks(monsters, mi, &atk);
    let live_target = if !self_target && (monsters[mi].flags & (MONS_FLAG_HAS_TARGET | 0x10)) != 0 {
        target_position(objects, monsters, mi, (atk.flags & 0x4) != 0, lead_ticks)
    } else {
        None
    };
    let use_saved_aim = (monsters[mi].flags & 0x8000) != 0 || live_target.is_none();
    let (target_pos, target_mi, yaw, mut launch_pos) = if let Some((tpos, _, tmi)) = live_target {
        let dx = tpos[0].wrapping_sub(ox);
        let dy = tpos[1].wrapping_sub(oy);
        let yaw = if dx != 0 || dy != 0 {
            arctangent(dx, dy)
        } else {
            facing
        };
        let lpos = get_object_projectile_launch_position(data, &objects[obj_idx], None, yaw);
        (tpos, tmi, yaw, lpos)
    } else {
        let dfac = monsters[mi].desired_facing;
        let lpos = get_object_projectile_launch_position(data, &objects[obj_idx], None, dfac);
        let tidx = (((i32::from(dfac) + 0x20) & 0xffff) >> 6) as usize;
        let t = trig_tables();
        let fx = lpos[0] + ((i32::from(t.cosine[tidx]) * i32::from(atk.max_range)) >> 14);
        let fy = lpos[1] + ((i32::from(t.sine[tidx]) * i32::from(atk.max_range)) >> 14);
        let max_x = i32::from(data.mesh.mesh.submesh_w) * 32 * 0x200;
        let max_y = i32::from(data.mesh.mesh.submesh_h) * 32 * 0x200;
        let fz = if (0..max_x).contains(&fx) && (0..max_y).contains(&fy) {
            get_mesh_height(&data.mesh.mesh, fx, fy, MeshHeightMode::Physical)
        } else {
            lpos[2]
        };
        ([fx, fy, fz], None, dfac, lpos)
    };

    let is_melee = (proj_def.tag.flags & PROJ_FLAG_DETONATES_AT_CREATION) != 0;
    let is_lightning = (proj_def.tag.flags & PROJ_FLAG_LIGHTNING) != 0;
    let obj_def_flags = proj_def
        .tag
        .object_tag
        .and_then(|id| data.object_defs.get(&id))
        .map_or(0, |d| d.flags);
    let follows_ground = (obj_def_flags & OBJE_FLAG_FOLLOWS_GROUND) != 0;

    let mut atk_vel = if monsters[mi].attack_vel != 0 {
        monsters[mi].attack_vel
    } else {
        atk.velocity
    };

    let mut solved_aim: Option<(u16, u16)> = None;
    if live_target.is_some() {
        if is_melee {
            if (atk.flags & 0x40) == 0 {
                let melee_dist = distance_2d(ox, oy, target_pos[0], target_pos[1]);
                let mut reachable = melee_dist <= i32::from(atk.max_range);
                if reachable
                    && (objects[obj_idx].flags & 0x80) != 0
                    && (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
                    && let Some(tmi) = target_mi
                    && tmi < monsters.len()
                    && (objects[monsters[tmi].object_index].flags & 0x1000) != 0
                {
                    reachable = false;
                }
                if !reachable {
                    monsters[mi].flags |= 0x1_0000;
                }
            }
        } else if follows_ground {
            let ldx = target_pos[0].wrapping_sub(launch_pos[0]);
            let ldy = target_pos[1].wrapping_sub(launch_pos[1]);
            let launch_yaw = if ldx != 0 || ldy != 0 {
                arctangent(ldx, ldy)
            } else {
                yaw
            };
            solved_aim = Some((0u16, launch_yaw));
        } else {
            let dist_2d = distance_2d(ox, oy, target_pos[0], target_pos[1]);
            let dz_obj = target_pos[2].wrapping_sub(oz);
            let bypass_fixed_pitch =
                (atk.flags & ATTACK_FLAG_LOBBED) != 0 && dz_obj < -0x300 && dist_2d < 0x800;
            let high_arc = (atk.flags & ATTACK_FLAG_INDIRECT) != 0;
            let sol = if (atk.flags & ATTACK_FLAG_FIXED_PITCH) != 0 && !bypass_fixed_pitch {
                let p = ((arctangent(-dz_obj, dist_2d) as i16) >> 1) as u16;
                solve_lobbed_trajectory(data, proj_def, launch_pos, target_pos, atk_vel, p).map(
                    |(p, t, v)| {
                        atk_vel = v;
                        monsters[mi].attack_vel = v;
                        (p, t)
                    },
                )
            } else {
                solve_ballistic_trajectory(
                    data, proj_def, launch_pos, target_pos, atk_vel, high_arc,
                )
            };
            match sol {
                Some((p, _)) => {
                    let ldx = target_pos[0].wrapping_sub(launch_pos[0]);
                    let ldy = target_pos[1].wrapping_sub(launch_pos[1]);
                    let launch_yaw = if ldx != 0 || ldy != 0 {
                        arctangent(ldx, ldy)
                    } else {
                        yaw
                    };
                    solved_aim = Some((p, launch_yaw));
                }
                None => {
                    monsters[mi].flags |= 0x1_0000;
                }
            }
        }
    }

    let miss_roll = rng.draw(SITE_ATTACK_MISS);
    let missed = atk.miss_fraction > miss_roll;

    if !missed {
        monsters[mi].flags |= 0x2000;
        monsters[mi].flags2 &= !0x8000;
        let proj_target = if (monsters[mi].flags & 0x8000) != 0 {
            None
        } else if self_target {
            Some(mi)
        } else {
            target_mi
        };
        if (proj_def.tag.flags & PROJ_FLAG_SNAP_TO_TARGET) != 0
            && let Some(tmi) = proj_target
            && tmi < monsters.len()
        {
            let to = &objects[monsters[tmi].object_index];
            launch_pos = [
                to.x,
                to.y,
                to.z + ((i32::from(to.min_z) + i32::from(to.max_z)) >> 1),
            ];
        }

        let (pitch, fire_yaw) = if is_melee || is_lightning {
            (monsters[mi].attack_pitch, yaw)
        } else if use_saved_aim {
            (monsters[mi].attack_pitch, monsters[mi].desired_facing)
        } else {
            solved_aim.unwrap_or((monsters[mi].attack_pitch, monsters[mi].desired_facing))
        };

        let p_idx = (((i32::from(pitch) + 0x20) & 0xffff) >> 6) as usize;
        let y_idx = (((i32::from(fire_yaw) + 0x20) & 0xffff) >> 6) as usize;
        let t = trig_tables();
        let speed = i32::from(atk_vel);
        let horiz = (i32::from(t.cosine[p_idx]) * speed) >> 14;
        let mut vx = ((i32::from(t.cosine[y_idx]) * horiz) >> 14) as i16;
        let mut vy = ((i32::from(t.sine[y_idx]) * horiz) >> 14) as i16;
        let mut vz = ((i32::from(t.sine[p_idx]) * speed) >> 14) as i16;

        if atk.error > 0 {
            let exp = get_monster_experience(data, objects, monsters, mi);
            let err = (i32::from(atk.error) - i32::from(atk.error_experience) * exp).max(0);
            if err > 0 {
                let span = err * 2 + 1;
                let ex = rng.draw_scaled(SITE_ATTACK_ERROR, span) - err;
                let ey = rng.draw_scaled(SITE_ATTACK_ERROR, span) - err;
                let ez = rng.draw_scaled(SITE_ATTACK_ERROR, span) - err;
                vx = vx.wrapping_add(ex as i16);
                vy = vy.wrapping_add(ey as i16);
                vz = vz.wrapping_add(ez as i16);
            }
        }

        let mut spawned_pidx: Option<usize> = None;
        if is_melee {
            if let Some(pidx) = crate::projectiles::spawn_projectile_with_id(
                data,
                rng,
                objects,
                projectiles,
                proj_tag,
                ProjectileSpawn {
                    x: launch_pos[0],
                    y: launch_pos[1],
                    z: launch_pos[2],
                    facing: yaw,
                    vx,
                    vy,
                    vz,
                },
                sound.as_mut(),
                datum_ids.as_deref_mut(),
            ) {
                let p_obj = projectiles[pidx].object_index;
                objects[p_obj].owner_object = Some(obj_idx);
                projectiles[pidx].owner_monster = Some(mi);
                projectiles[pidx].owner_team = my_team;
                projectiles[pidx].target_monster = proj_target;
                projectiles[pidx].target_pos = Some(target_pos);
                if (proj_def.tag.flags & PROJ_FLAG_MARK_TARGET) != 0
                    && let Some(tmi) = proj_target
                    && tmi < monsters.len()
                {
                    let toi = monsters[tmi].object_index;
                    objects[toi].flags |= 0x0200_0000;
                }
                crate::projectiles::emit_immediate_proj_lpgr(
                    tick,
                    data,
                    objects,
                    monsters,
                    projectiles,
                    pidx,
                    visual_events.as_deref_mut(),
                );
                if proj_target.is_some()
                    || (proj_def.tag.flags & PROJ_FLAG_DETONATES_WITHOUT_TARGET) != 0
                {
                    let mut dctx = M3SimCtx {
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
                        datum_ids: datum_ids.as_deref_mut(),
                        fire: None,
                        scenery_grid: None,
                    };
                    crate::projectiles::detonate_projectile_ctx(
                        &mut dctx,
                        pidx,
                        0,
                        crate::projectiles::DetonationOpts {
                            hit_monster: proj_target,
                            ..crate::projectiles::DetonationOpts::default()
                        },
                    );
                    if projectiles[pidx].alive {
                        projectiles[pidx].alive = false;
                        crate::projectiles::free_projectile_object(
                            datum_ids.as_deref_mut(),
                            objects,
                            p_obj,
                        );
                    }
                } else {
                    projectiles[pidx].alive = false;
                    crate::projectiles::free_projectile_object(
                        datum_ids.as_deref_mut(),
                        objects,
                        p_obj,
                    );
                }
            }
        } else if is_lightning {
            if let Some(pidx) = crate::projectiles::spawn_projectile_with_id(
                data,
                rng,
                objects,
                projectiles,
                proj_tag,
                ProjectileSpawn {
                    x: launch_pos[0],
                    y: launch_pos[1],
                    z: launch_pos[2],
                    facing: yaw,
                    vx,
                    vy,
                    vz,
                },
                sound.as_mut(),
                datum_ids.as_deref_mut(),
            ) {
                spawned_pidx = Some(pidx);
                let p_obj = projectiles[pidx].object_index;
                objects[p_obj].owner_object = Some(obj_idx);
                projectiles[pidx].owner_monster = Some(mi);
                projectiles[pidx].owner_team = my_team;
                projectiles[pidx].target_monster = proj_target;
                projectiles[pidx].target_pos = Some(target_pos);
                let target_obj = proj_target
                    .filter(|&tmi| tmi < monsters.len())
                    .map(|tmi| monsters[tmi].object_index);
                if !crate::projectiles::init_projectile_lightning(
                    data,
                    rng,
                    objects,
                    projectiles,
                    pidx,
                    Some(obj_idx),
                    target_obj,
                    target_pos,
                ) {
                    projectiles[pidx].alive = false;
                    crate::projectiles::free_projectile_object(
                        datum_ids.as_deref_mut(),
                        objects,
                        p_obj,
                    );
                    spawned_pidx = None;
                } else if (proj_def.tag.flags & PROJ_FLAG_DETONATES_WITHOUT_TARGET) != 0 {
                    crate::projectiles::emit_immediate_proj_lpgr(
                        tick,
                        data,
                        objects,
                        monsters,
                        projectiles,
                        pidx,
                        visual_events.as_deref_mut(),
                    );
                    let mut dctx = M3SimCtx {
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
                        datum_ids: datum_ids.as_deref_mut(),
                        fire: None,
                        scenery_grid: None,
                    };
                    crate::projectiles::detonate_projectile_ctx(
                        &mut dctx,
                        pidx,
                        0,
                        crate::projectiles::DetonationOpts {
                            hit_monster: proj_target,
                            ..crate::projectiles::DetonationOpts::default()
                        },
                    );
                    if projectiles[pidx].alive {
                        projectiles[pidx].alive = false;
                        crate::projectiles::free_projectile_object(
                            datum_ids.as_deref_mut(),
                            objects,
                            p_obj,
                        );
                    }
                    spawned_pidx = None;
                }
            }
        } else if let Some(pidx) = crate::projectiles::spawn_projectile_with_id(
            data,
            rng,
            objects,
            projectiles,
            proj_tag,
            ProjectileSpawn {
                x: launch_pos[0],
                y: launch_pos[1],
                z: launch_pos[2],
                facing: fire_yaw,
                vx,
                vy,
                vz,
            },
            sound.as_mut(),
            datum_ids.as_deref_mut(),
        ) {
            spawned_pidx = Some(pidx);
            let p_obj = projectiles[pidx].object_index;
            objects[p_obj].owner_object = Some(obj_idx);
            projectiles[pidx].owner_monster = Some(mi);
            projectiles[pidx].owner_team = my_team;
            projectiles[pidx].target_monster = proj_target;
            projectiles[pidx].target_pos = Some(target_pos);
            projectiles[pidx].flags |= 0x10;
            if (proj_def.tag.flags & PROJ_FLAG_MARK_TARGET) != 0
                && let Some(tmi) = proj_target
                && tmi < monsters.len()
            {
                let toi = monsters[tmi].object_index;
                objects[toi].flags |= 0x0200_0000;
            }
            if (proj_def.tag.flags & PROJ_FLAG_DETONATES_WITHOUT_TARGET) != 0 {
                crate::projectiles::emit_immediate_proj_lpgr(
                    tick,
                    data,
                    objects,
                    monsters,
                    projectiles,
                    pidx,
                    visual_events.as_deref_mut(),
                );
                let mut dctx = M3SimCtx {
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
                    datum_ids: datum_ids.as_deref_mut(),
                    fire: None,
                    scenery_grid: None,
                };
                crate::projectiles::detonate_projectile_ctx(
                    &mut dctx,
                    pidx,
                    0,
                    crate::projectiles::DetonationOpts {
                        hit_monster: proj_target,
                        ..crate::projectiles::DetonationOpts::default()
                    },
                );
                if projectiles[pidx].alive {
                    projectiles[pidx].alive = false;
                    crate::projectiles::free_projectile_object(
                        datum_ids.as_deref_mut(),
                        objects,
                        p_obj,
                    );
                }
                spawned_pidx = None;
            }
        }
        if (atk.flags & 0x20) != 0 {
            if let Some(coi) = monsters[mi].carried_object.take() {
                let old_id = objects.get(coi).map_or(0, |o| o.identifier);
                crate::setup::delete_object_slot_opt(datum_ids.as_deref_mut(), objects, coi);
                if let Some(pidx) = spawned_pidx
                    && projectiles[pidx].alive
                {
                    let p_obj = projectiles[pidx].object_index;
                    crate::setup::set_object_identifier_opt(
                        datum_ids.as_deref_mut(),
                        objects,
                        p_obj,
                        old_id,
                    );
                }
            }
            monsters[mi].carried_artifact = None;
        }
        if (atk.flags & 0x10) != 0 {
            monsters[mi].ammo_remaining = monsters[mi].ammo_remaining.wrapping_sub(1);
        }
        if atk.mana_cost > 0 {
            monsters[mi].mana =
                (i32::from(monsters[mi].mana) - i32::from(atk.mana_cost)).max(0) as i16;
        }
        monsters[mi].flags2 &= !0x200;
        if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) == 0 {
            monsters[mi].flags &= !0x11;
        } else {
            monsters[mi].flags &= !0x10;
        }
    }

    if monsters[mi].alive {
        let exp = get_monster_experience(data, objects, monsters, mi);
        let jitter = (i32::from(rng.draw(SITE_ATTACK_RECOVERY)) * 6) >> 16;
        let rec = jitter + i32::from(atk.recovery) - i32::from(atk.recovery_experience) * exp;
        monsters[mi].timer_b2 = monsters[mi].timer_b2.wrapping_add(rec as i16);
    }
}

pub(super) fn fire_interrupted_monster_attack(ctx: &mut M3SimCtx<'_>, mi: usize) {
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
    let datum_ids = &mut ctx.datum_ids;
    if (monsters[mi].flags & 0x2000) != 0 {
        return;
    }
    let atk_idx = monsters[mi].attack_index;
    if !(0..4).contains(&atk_idx) {
        return;
    }
    let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag) else {
        return;
    };
    let atk = mons_def.attacks[atk_idx as usize];
    let proj_tag = if (atk.flags & 0x20) != 0 {
        if let Some(tag) = monsters[mi]
            .carried_object
            .and_then(|coi| objects.get(coi))
            .and_then(|o| o.dormant_proj_tag)
        {
            if let Some(d) = datum_ids.as_deref_mut() {
                d.set_carried_attack_projectile(monsters[mi].monster_tag, atk_idx as usize, tag);
            }
            Some(tag)
        } else {
            crate::setup::effective_attack_projectile_opt(
                datum_ids.as_deref(),
                monsters[mi].monster_tag,
                atk_idx as usize,
                &atk,
            )
        }
    } else {
        atk.projectile
    };
    let Some(proj_tag) = proj_tag else {
        return;
    };
    let obj_idx = monsters[mi].object_index;
    if objects[obj_idx].is_skeletal {
        let _ = rng.draw(crate::projectiles::SITE_SKAN_ANIM);
    }

    let miss_roll = rng.draw(SITE_ATTACK_MISS);
    let missed = atk.miss_fraction > miss_roll;

    if !missed {
        monsters[mi].flags |= 0x2000;
        monsters[mi].flags2 &= !0x8000;
        let orig_yaw = monsters[mi].desired_facing;
        let mut yaw = orig_yaw;
        let launch_pos = get_object_projectile_launch_position(data, &objects[obj_idx], None, yaw);
        let target_pos = {
            let tidx = (((i32::from(orig_yaw) + 0x20) & 0xffff) >> 6) as usize;
            let t = trig_tables();
            let tx = ((i32::from(t.cosine[tidx]) * i32::from(atk.max_range)) >> 14)
                .wrapping_add(launch_pos[0]);
            let ty = ((i32::from(t.sine[tidx]) * i32::from(atk.max_range)) >> 14)
                .wrapping_add(launch_pos[1]);
            let max_x = i32::from(data.mesh.mesh.submesh_w) * 32 * 0x200;
            let max_y = i32::from(data.mesh.mesh.submesh_h) * 32 * 0x200;
            let tz = if (0..max_x).contains(&tx) && (0..max_y).contains(&ty) {
                get_mesh_height(&data.mesh.mesh, tx, ty, MeshHeightMode::Physical)
            } else {
                launch_pos[2]
            };
            [tx, ty, tz]
        };
        let mut vel = i32::from(monsters[mi].attack_vel);
        let half_vel = vel >> 1;
        if half_vel != 0 {
            vel = half_vel + (i32::from(rng.draw(SITE_ATTACK_VEL)) % half_vel);
        }
        let self_target = (atk.flags & 0x40) != 0
            || ((monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
                && monsters[mi].target == Some(mi));
        let base_pitch = if self_target {
            0u16
        } else {
            monsters[mi].attack_pitch
        };
        let dpitch = i32::from(rng.draw(SITE_ATTACK_ERROR) & 0x1fff);
        let pitch = base_pitch.wrapping_add(0x1000).wrapping_sub(dpitch as u16);
        let dyaw = i32::from(rng.draw(SITE_ATTACK_ERROR) & 0x1fff);
        yaw = yaw.wrapping_add(0x1000).wrapping_sub(dyaw as u16);

        let spawn_proj_tag = if (atk.flags & 0x10) != 0 {
            mons_def.proj_ammo.unwrap_or(proj_tag)
        } else {
            proj_tag
        };
        if let Some(proj_def) = data.proj_defs.get(&spawn_proj_tag) {
            let p_idx = (((i32::from(pitch) + 0x20) & 0xffff) >> 6) as usize;
            let y_idx = (((i32::from(yaw) + 0x20) & 0xffff) >> 6) as usize;
            let t = trig_tables();
            let horiz = (i32::from(t.cosine[p_idx]) * vel) >> 14;
            let mut vx = ((i32::from(t.cosine[y_idx]) * horiz) >> 14) as i16;
            let mut vy = ((i32::from(t.sine[y_idx]) * horiz) >> 14) as i16;
            let mut vz = ((i32::from(t.sine[p_idx]) * vel) >> 14) as i16;
            if atk.error > 0 {
                let exp = get_monster_experience(data, objects, monsters, mi);
                let err = (i32::from(atk.error) - i32::from(atk.error_experience) * exp).max(0);
                if err > 0 {
                    let span = err * 2 + 1;
                    let ex = rng.draw_scaled(SITE_ATTACK_ERROR, span) - err;
                    let ey = rng.draw_scaled(SITE_ATTACK_ERROR, span) - err;
                    let ez = rng.draw_scaled(SITE_ATTACK_ERROR, span) - err;
                    vx = vx.wrapping_add(ex as i16);
                    vy = vy.wrapping_add(ey as i16);
                    vz = vz.wrapping_add(ez as i16);
                }
            }
            let my_team = monsters[mi].team;

            let mut spawned_pidx: Option<usize> = None;
            if let Some(pidx) = crate::projectiles::spawn_projectile_with_id(
                data,
                rng,
                objects,
                projectiles,
                spawn_proj_tag,
                ProjectileSpawn {
                    x: launch_pos[0],
                    y: launch_pos[1],
                    z: launch_pos[2],
                    facing: yaw,
                    vx,
                    vy,
                    vz,
                },
                sound.as_mut(),
                datum_ids.as_deref_mut(),
            ) {
                spawned_pidx = Some(pidx);
                let p_obj = projectiles[pidx].object_index;
                objects[p_obj].owner_object = Some(obj_idx);
                projectiles[pidx].owner_monster = Some(mi);
                projectiles[pidx].owner_team = my_team;
                projectiles[pidx].target_monster = None;
                projectiles[pidx].target_pos = Some(target_pos);
                projectiles[pidx].flags |= 0x10;
                if (proj_def.tag.flags
                    & (PROJ_FLAG_DETONATES_AT_CREATION | PROJ_FLAG_DETONATES_WITHOUT_TARGET))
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
                    if (proj_def.tag.flags & PROJ_FLAG_DETONATES_WITHOUT_TARGET) != 0 {
                        let mut dctx = M3SimCtx {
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
                            mesh_effects: None,
                            datum_ids: datum_ids.as_deref_mut(),
                            fire: None,
                            scenery_grid: None,
                        };
                        crate::projectiles::detonate_projectile_ctx(
                            &mut dctx,
                            pidx,
                            0,
                            crate::projectiles::DetonationOpts::default(),
                        );
                        if projectiles[pidx].alive {
                            projectiles[pidx].alive = false;
                            crate::projectiles::free_projectile_object(
                                datum_ids.as_deref_mut(),
                                objects,
                                p_obj,
                            );
                        }
                    } else {
                        projectiles[pidx].alive = false;
                        crate::projectiles::free_projectile_object(
                            datum_ids.as_deref_mut(),
                            objects,
                            p_obj,
                        );
                    }
                    spawned_pidx = None;
                } else if (proj_def.tag.flags & PROJ_FLAG_LIGHTNING) != 0
                    && !crate::projectiles::init_projectile_lightning(
                        data,
                        rng,
                        objects,
                        projectiles,
                        pidx,
                        Some(obj_idx),
                        None,
                        target_pos,
                    )
                {
                    projectiles[pidx].alive = false;
                    crate::projectiles::free_projectile_object(
                        datum_ids.as_deref_mut(),
                        objects,
                        p_obj,
                    );
                }
            }
            if (atk.flags & 0x20) != 0 {
                if let Some(coi) = monsters[mi].carried_object.take() {
                    let old_id = objects.get(coi).map_or(0, |o| o.identifier);
                    crate::setup::delete_object_slot_opt(datum_ids.as_deref_mut(), objects, coi);
                    if let Some(pidx) = spawned_pidx
                        && projectiles[pidx].alive
                    {
                        let p_obj = projectiles[pidx].object_index;
                        crate::setup::set_object_identifier_opt(
                            datum_ids.as_deref_mut(),
                            objects,
                            p_obj,
                            old_id,
                        );
                    }
                }
                monsters[mi].carried_artifact = None;
            }
        } else if (atk.flags & 0x20) != 0 {
            if let Some(coi) = monsters[mi].carried_object.take() {
                crate::setup::delete_object_slot_opt(datum_ids.as_deref_mut(), objects, coi);
            }
            monsters[mi].carried_artifact = None;
        }
        if (atk.flags & 0x10) != 0 {
            monsters[mi].ammo_remaining = monsters[mi].ammo_remaining.wrapping_sub(1);
        }
        if atk.mana_cost > 0 {
            monsters[mi].mana =
                (i32::from(monsters[mi].mana) - i32::from(atk.mana_cost)).max(0) as i16;
        }
        monsters[mi].flags2 &= !0x200;
        if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) == 0 {
            monsters[mi].flags &= !0x11;
        } else {
            monsters[mi].flags &= !0x10;
        }
    }

    if monsters[mi].alive {
        let exp = get_monster_experience(data, objects, monsters, mi);
        let jitter = (i32::from(rng.draw(SITE_ATTACK_RECOVERY)) * 6) >> 16;
        let rec = jitter + i32::from(atk.recovery) - i32::from(atk.recovery_experience) * exp;
        monsters[mi].timer_b2 = monsters[mi].timer_b2.wrapping_add(rec as i16);
    }
}

pub fn monster_special_ability(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    let selected = data
        .monster_defs
        .get(&monsters[mi].monster_tag)
        .and_then(|mons_def| {
            if (monsters[mi].flags & 0x11) == 0x11 {
                return None;
            }
            mons_def.attacks.iter().enumerate().find_map(|(idx, atk)| {
                if !atk.is_valid() || (atk.flags & 0xc0) != 0xc0 {
                    return None;
                }
                if (atk.flags & 0x20) != 0 && monsters[mi].carried_object.is_none() {
                    return None;
                }
                if (atk.flags & 0x10) != 0 && monsters[mi].ammo_remaining < 1 {
                    return None;
                }
                if atk.mana_cost > 0 && monsters[mi].mana < atk.mana_cost {
                    return None;
                }
                Some((idx, *atk))
            })
        });

    if let Some((atk_idx, atk)) = selected {
        monsters[mi].flags &= !0x8000;
        let obj_idx = monsters[mi].object_index;
        if objects[obj_idx].is_skeletal {
            let _ = rng.draw(crate::projectiles::SITE_SKAN_ANIM);
        }
        let rolled_vel = if atk.velocity_delta > 0 {
            atk.velocity.wrapping_add(
                rng.draw_scaled(SITE_ATTACK_VEL, i32::from(atk.velocity_delta)) as i16,
            )
        } else {
            atk.velocity
        };
        monsters[mi].desired_facing = objects[obj_idx].facing;
        monsters[mi].attack_vel = rolled_vel;
        monsters[mi].attack_pitch = 0;
        monsters[mi].attack_flight_time = 0;
        monsters[mi].attack_index = atk_idx as i8;
        monsters[mi].flags &= !0xa000;
        set_monster_action(
            data,
            rng,
            objects,
            monsters,
            mi,
            ACTION_TURNING_TO_ATTACK,
            atk_idx as u8,
        );
        if monsters[mi].alive {
            let exp = get_monster_experience(data, objects, monsters, mi);
            let jitter = (i32::from(rng.draw(SITE_ATTACK_RECOVERY)) * 6) >> 16;
            let rec = jitter + i32::from(atk.recovery) - i32::from(atk.recovery_experience) * exp;
            monsters[mi].timer_b2 = monsters[mi].timer_b2.wrapping_add(rec as i16);
        }
        monsters[mi].flags |= 0x0100_0000;
    }
    monsters[mi].flags &= !0x0080_0000;
    monsters[mi].special_requested = false;
}

fn object_keyframe_ticks(data: &M3Data, obj: &M3Object) -> i32 {
    if !obj.is_skeletal {
        return 0;
    }
    let Some(skmd_id) = obj.skmd_tag else {
        return 0;
    };
    let Some(skan_tag) = data.skmd_defs.get(&skmd_id).and_then(|s| s.skan_tag) else {
        return 0;
    };
    let (Some(skan), Some(meta)) = (data.skan_defs.get(&skan_tag), data.skan_meta.get(&skan_tag))
    else {
        return 0;
    };
    let Some(anim_idx) = obj.current_anim else {
        return 0;
    };
    let anim_idx = usize::from(anim_idx);
    let Some(anim) = skan.animations.get(anim_idx) else {
        return 0;
    };
    let frame_count = anim.frames.len() as i32;
    let mut keyframe = frame_count >> 1;
    for (idx, frame) in anim.frames.iter().enumerate() {
        if frame.header_words[2] != 0xffff && (frame.header_words[2] & 0x800) != 0 {
            keyframe = idx as i32;
            break;
        }
    }
    let fps = i32::from(meta.anim_fps.get(anim_idx).copied().unwrap_or(0));
    ((keyframe * fps) / 30) >> 8
}

pub fn start_monster_attack(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    atk_idx: usize,
) {
    start_monster_attack_with_datum_ids(data, rng, objects, monsters, mi, atk_idx, None);
}

pub(crate) fn start_monster_attack_with_datum_ids(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    atk_idx: usize,
    datum_ids: Option<&crate::setup::DatumIds>,
) {
    let obj_idx = monsters[mi].object_index;
    let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag) else {
        return;
    };
    let atk = mons_def.attacks[atk_idx];
    monsters[mi].attack_index = atk_idx as i8;
    set_monster_action(
        data,
        rng,
        objects,
        monsters,
        mi,
        ACTION_ATTACKING,
        atk_idx as u8,
    );

    if (monsters[mi].flags & 0x0080_0000) != 0 {
        monsters[mi].flags = (monsters[mi].flags & !0x0080_0000) | 0x0100_0000;
        monsters[mi].special_requested = false;
    }

    let is_melee = crate::setup::effective_attack_projectile_opt(
        datum_ids,
        monsters[mi].monster_tag,
        atk_idx,
        &atk,
    )
    .and_then(|tag| data.proj_defs.get(&tag))
    .is_some_and(|p| (p.tag.flags & PROJ_FLAG_DETONATES_AT_CREATION) != 0);
    let mflags = monsters[mi].flags;
    if is_melee
        && (mflags & 0x10) == 0
        && (mflags & 0x8) != 0
        && (atk.flags & 0x40) == 0
        && let Some(ti) = monsters[mi].target
        && ti < monsters.len()
        && let Some(target_def) = data.monster_defs.get(&monsters[ti].monster_tag)
    {
        let ticks = object_keyframe_ticks(data, &objects[obj_idx]) + 4;
        let block_anim = if (target_def.flags & 0x0020_0000) != 0 {
            target_def.u16_at(0x1a)
        } else {
            target_def.u16_at(0x12)
        };
        if block_anim != 0xffff
            && monsters[ti].target == Some(mi)
            && monsters[ti].action == ACTION_TURNING_TO_MOVE
            && monsters[ti].timer_b2 < 10
            && ticks > 4
            && ticks < 30
            && rng.draw(SITE_ATTACK_BLOCK) < target_def.u16_at(0x226)
        {
            monsters[ti].timer_b2 = monsters[ti].timer_b2.wrapping_add(30);
            set_monster_action(
                data,
                rng,
                objects,
                monsters,
                ti,
                ACTION_FLINCHING,
                ticks as u8,
            );
        }
    }
}

pub(super) fn step_monster_attacking_ctx(ctx: &mut M3SimCtx<'_>, mi: usize) {
    let obj_idx = ctx.monsters[mi].object_index;
    let keyframe_hit = (ctx.objects[obj_idx].flags & 0x2) != 0;

    if keyframe_hit {
        fire_monster_attack_ctx(ctx, mi);
    }

    if !ctx.monsters[mi].alive {
        return;
    }
    if (ctx.objects[obj_idx].flags & 0x4) == 0 {
        return;
    }

    let atk_idx = ctx.monsters[mi].attack_index;
    if atk_idx >= 0 {
        let mflags = ctx.monsters[mi].flags;
        let can_repeat = if (mflags & 1) != 0 {
            true
        } else {
            ctx.data
                .monster_defs
                .get(&ctx.monsters[mi].monster_tag)
                .and_then(|d| d.attacks.get(atk_idx as usize))
                .is_some_and(|a| (a.flags & 0x40) != 0)
        };
        if can_repeat && (mflags & 0x8000) == 0 {
            let rem = ctx.monsters[mi].blocked_ticks.wrapping_sub(1);
            ctx.monsters[mi].blocked_ticks = rem;
            if rem > 0 {
                ctx.monsters[mi].flags &= !0x2000;
                return;
            }
        }
    }

    ctx.monsters[mi].attack_index = -1;
    ctx.monsters[mi].special_requested = false;
    set_most_appropriate_monster_action(ctx.data, ctx.rng, ctx.objects, ctx.monsters, mi);
}

pub fn step_monster_flinching(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    let next = (monsters[mi].sub_action as i8).wrapping_sub(1);
    monsters[mi].sub_action = next as u8;
    if next < 0 {
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
    }
}

pub fn step_monster_turning_to_attack(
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

    let smooth = monsters[mi].sub_action == 0x16
        || (mons_def.flags & 0x1) != 0
        || objects[obj_idx].is_skeletal;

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

    if recalc_angle {
        monsters[mi].field_0f = 15;
    }

    let delta = angle_delta(objects[obj_idx].facing, monsters[mi].desired_facing);
    let turn_rate = i32::from(mons_def.u16_at(0x7c));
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
        let atk_idx = monsters[mi].attack_index;
        if (0..4).contains(&atk_idx) {
            start_monster_attack(data, rng, objects, monsters, mi, atk_idx as usize);
        } else {
            set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
        }
        monsters[mi].desired_facing
    };
    objects[obj_idx].facing = new_facing;
    if (mons_def.flags & 0x80_0000) != 0 {
        let mode = if (objects[obj_idx].flags & crate::physics::OBJ_FLAG_FLOATS) == 0 {
            crate::physics::MeshHeightMode::Physical
        } else {
            crate::physics::MeshHeightMode::Surface
        };
        crate::monsters::align_object_to_mesh(&data.mesh.mesh, &mut objects[obj_idx], mode);
    }
}
