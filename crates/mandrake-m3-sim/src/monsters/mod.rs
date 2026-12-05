mod actions;
mod animation;
mod movement;
mod pathing;
mod update;

pub use actions::*;
pub use animation::*;
pub use movement::*;
use pathing::*;
pub use update::*;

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
