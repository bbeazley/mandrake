mod frustum;
mod pass;
#[cfg(test)]
mod tests;

pub use frustum::{
    SunShadowBounds, SunShadowFrustum, camera_horizontal_right_xz, sun_shadow_bounds_for_camera,
    sun_shadow_bounds_for_camera_with_height, sun_shadow_focus,
};
pub use pass::{Myth2ShadowScene, SunShadowMap};

use crate::point_shadow::BILLBOARD_SHADOW_SKIP_MASK;
use bytemuck::{Pod, Zeroable};
use mandrake_view::billboard::BillboardInstance;

#[cfg(not(target_arch = "wasm32"))]
pub const SUN_SHADOW_MAP_SIZE: u32 = 4096;
#[cfg(target_arch = "wasm32")]
pub const SUN_SHADOW_MAP_SIZE: u32 = 2048;
pub const SUN_SHADOW_HALF_EXTENT: f32 = 44.0;
pub const SUN_SHADOW_BACK_DIST: f32 = 160.0;
pub const SUN_SHADOW_FORWARD_DIST: f32 = 120.0;
pub const SUN_SHADOW_BASE_BIAS: f32 = 0.0005;
pub const SUN_SHADOW_SLOPE_BIAS: f32 = 0.0012;
pub const SUN_SHADOW_PCF_RADIUS_TEXELS: f32 = 1.35;
pub const DEFAULT_SUN_SOFTNESS: f32 = 1.0;
pub const SUN_PCSS_PENUMBRA_PER_UNIT: f32 = 0.085;
pub const SUN_PCSS_MAX_WORLD_RADIUS: f32 = 1.35;
pub const SUN_PCSS_MAX_RADIUS_TEXELS: f32 = 42.0;

#[inline]
pub const fn clamped_sun_shadow_map_size(max_texture_dimension_2d: u32) -> u32 {
    let limit = if max_texture_dimension_2d > 0 {
        max_texture_dimension_2d
    } else {
        1
    };
    if SUN_SHADOW_MAP_SIZE < limit {
        SUN_SHADOW_MAP_SIZE
    } else {
        limit
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct SunShadowUniforms {
    pub light_view_proj: [[f32; 4]; 4],
    pub sun_dir_intensity: [f32; 4],
    pub sun_color_shadow: [f32; 4],
    pub shadow_params: [f32; 4],
    pub pcf_params: [f32; 4],
}

impl Default for SunShadowUniforms {
    fn default() -> Self {
        Self::disabled()
    }
}

impl SunShadowUniforms {
    pub const fn disabled() -> Self {
        let texel = 1.0 / SUN_SHADOW_MAP_SIZE as f32;
        let radius = SUN_SHADOW_PCF_RADIUS_TEXELS * texel;
        Self {
            light_view_proj: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            sun_dir_intensity: [0.0, 1.0, 0.0, 0.0],
            sun_color_shadow: [1.0, 0.85, 0.65, 0.0],
            shadow_params: [0.0, texel, SUN_SHADOW_BASE_BIAS, SUN_SHADOW_SLOPE_BIAS],
            pcf_params: [radius, radius, 0.0, 0.0],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SunShadowConfig {
    pub sun_dir: [f32; 3],
    pub sun_color: [f32; 3],
    pub sun_intensity: f32,
    pub sun_shadow_strength: f32,
    pub sun_softness: f32,
    pub focus: [f32; 3],
    pub half_x: f32,
    pub half_y: f32,
    pub cam_right_xz: [f32; 2],
}

impl SunShadowConfig {
    pub fn is_active(&self) -> bool {
        self.sun_intensity > 0.0 || self.sun_shadow_strength > 0.0
    }
}

#[inline]
pub fn is_sun_shadow_caster_billboard(b: &BillboardInstance) -> bool {
    (b.flags & BILLBOARD_SHADOW_SKIP_MASK) == 0 && b.tint[3] >= 0.7
}
