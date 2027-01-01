mod decode;
mod emit;
mod sim;
#[cfg(test)]
mod tests;

use mandrake_common::world::LocalRandom;

pub use decode::{LpgrDef, PhysDef, SpriAnimDef, SpriDef, SpriLayerDef};
pub use sim::{LpgrGroup, LpgrGroupState, LpgrParticle};

pub const M3_BILLBOARD_FLAG_PREMULT_ADDITIVE: u32 = 1 << 21;

pub const LPGR_FLAG_DECREMENT_TARGET_ON_DEATH: u32 = 0x0000_0001;
pub const LPGR_FLAG_WIND: u32 = 0x0000_0002;
pub const LPGR_FLAG_DIES_BELOW_SURFACE: u32 = 0x0000_0004;
pub const LPGR_FLAG_HAS_LIFESPAN: u32 = 0x0000_0008;
pub const LPGR_FLAG_TRACKS_AGE: u32 = 0x0000_0010;
pub const LPGR_FLAG_STATIC_ANIM: u32 = 0x0000_0020;
pub const LPGR_FLAG_HAS_FADE_IN: u32 = 0x0000_0040;
pub const LPGR_FLAG_HAS_DURATION: u32 = 0x0000_0080;
pub const LPGR_FLAG_HAS_FADE_OUT: u32 = 0x0000_0100;
pub const LPGR_FLAG_FADE_IN_ALPHA: u32 = 0x0000_0200;
pub const LPGR_FLAG_FADE_IN_COUNT: u32 = 0x0000_0400;
pub const LPGR_FLAG_MOVES_WITH_OWNER: u32 = 0x0000_1000;
pub const LPGR_FLAG_FADE_OUT_ALPHA: u32 = 0x0000_2000;
pub const LPGR_FLAG_FADE_OUT_COUNT: u32 = 0x0000_4000;
pub const LPGR_FLAG_FADE_OUT_STOP_SPAWN: u32 = 0x0000_8000;
pub const LPGR_FLAG_DIES_WHEN_EMPTY: u32 = 0x0001_0000;
pub const LPGR_FLAG_HAS_DELAY: u32 = 0x0002_0000;
pub const LPGR_FLAG_FADE_IN_SCALE: u32 = 0x0004_0000;
pub const LPGR_FLAG_FADE_OUT_SCALE: u32 = 0x0008_0000;
pub const LPGR_FLAG_FIXED_BIRTH_ORIGIN: u32 = 0x0010_0000;
pub const LPGR_FLAG_EVEN_ANGLES: u32 = 0x0020_0000;
pub const LPGR_FLAG_SPAWN_ONE_PER_TICK: u32 = 0x0080_0000;
pub const LPGR_FLAG_USE_OWNER_COLOR: u32 = 0x0800_0000;
pub const LPGR_FLAG_IS_MODEL: u32 = 0x1000_0000;
pub const LPGR_FLAG_IS_SPRITE: u32 = 0x4000_0000;
pub const LPGR_FLAG_RADIAL_ROTATION: u32 = 0x8000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LpgrTargetBounds {
    pub origin_fixed: [i32; 3],
    pub radius: i16,
    pub min_z: i16,
    pub max_z: i16,
}

#[derive(Clone, Debug)]
pub struct LocalRng {
    inner: LocalRandom,
}

impl LocalRng {
    pub fn new(seed: u32) -> Self {
        Self {
            inner: LocalRandom::new(seed),
        }
    }

    pub fn next_u16(&mut self) -> u16 {
        self.inner.next_u16()
    }

    pub fn range_i32(&mut self, delta: i32) -> i32 {
        if delta < 1 {
            0
        } else {
            ((i64::from(self.next_u16()) * i64::from(delta)) >> 16) as i32
        }
    }

    pub fn range_i16(&mut self, delta: i16) -> i16 {
        if delta < 1 {
            0
        } else {
            ((i32::from(delta) * i32::from(self.next_u16())) >> 16) as i16
        }
    }

    pub fn range_u16(&mut self, delta: u16) -> u16 {
        if delta == 0 {
            0
        } else {
            ((u32::from(delta) * u32::from(self.next_u16())) >> 16) as u16
        }
    }
}
