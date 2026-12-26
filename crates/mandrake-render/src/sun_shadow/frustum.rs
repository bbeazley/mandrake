use super::{
    DEFAULT_SUN_SOFTNESS, SUN_PCSS_MAX_RADIUS_TEXELS, SUN_PCSS_MAX_WORLD_RADIUS,
    SUN_PCSS_PENUMBRA_PER_UNIT, SUN_SHADOW_BACK_DIST, SUN_SHADOW_BASE_BIAS,
    SUN_SHADOW_FORWARD_DIST, SUN_SHADOW_HALF_EXTENT, SUN_SHADOW_MAP_SIZE,
    SUN_SHADOW_PCF_RADIUS_TEXELS, SUN_SHADOW_SLOPE_BIAS, SunShadowConfig, SunShadowUniforms,
};
use crate::point_shadow::{POINT_SHADOW_ALPHA_CUTOFF, PointShadowFaceUniforms};

const SUN_SHADOW_MAX_FOCUS_DIST: f32 = 32.0;
const SUN_SHADOW_MAX_GROUND_DIST: f32 = 48.0;
const SUN_SHADOW_MIN_HALF_X: f32 = 14.0;
pub(super) const SUN_SHADOW_MIN_HALF_Y: f32 = 8.0;
pub(super) const SUN_SHADOW_MAX_HALF_EXTENT: f32 = 46.0;
const SUN_SHADOW_EXTENT_STEP: f32 = 2.0;
const SUN_SHADOW_EXTENT_MARGIN_SCALE: f32 = 1.14;
const SUN_SHADOW_EXTENT_MARGIN_PAD: f32 = 1.0;
const SUN_SHADOW_VERTICAL_BELOW: f32 = 12.0;
const SUN_SHADOW_VERTICAL_ABOVE: f32 = 18.0;
const SUN_SHADOW_HEIGHT_SAMPLE_BELOW: f32 = 4.0;
const SUN_SHADOW_HEIGHT_SAMPLE_ABOVE: f32 = 10.0;
pub(super) const SUN_SHADOW_MAX_CASTER_HEIGHT: f32 = 8.0;
pub(super) const SUN_SHADOW_MAX_CASTER_REACH: f32 = 48.0;
const SUN_SHADOW_CASTER_XZ_MARGIN: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SunShadowBounds {
    pub focus: [f32; 3],
    pub half_x: f32,
    pub half_y: f32,
    pub ground_xz_min: [f32; 2],
    pub ground_xz_max: [f32; 2],
    pub cam_right_xz: [f32; 2],
}

impl SunShadowBounds {
    pub fn fallback(focus: [f32; 3]) -> Self {
        Self {
            focus,
            half_x: SUN_SHADOW_HALF_EXTENT,
            half_y: SUN_SHADOW_HALF_EXTENT,
            ground_xz_min: [
                focus[0] - SUN_SHADOW_HALF_EXTENT,
                focus[2] - SUN_SHADOW_HALF_EXTENT,
            ],
            ground_xz_max: [
                focus[0] + SUN_SHADOW_HALF_EXTENT,
                focus[2] + SUN_SHADOW_HALF_EXTENT,
            ],
            cam_right_xz: [0.0, 0.0],
        }
    }

    pub fn caster_xz_bounds(&self, sun_dir: [f32; 3]) -> ([f32; 2], [f32; 2]) {
        let sun = normalize3(sun_dir, [0.0, 1.0, 0.0]);
        let reach =
            (SUN_SHADOW_MAX_CASTER_HEIGHT / sun[1].max(0.08)).min(SUN_SHADOW_MAX_CASTER_REACH);
        let shift_x = sun[0] * reach;
        let shift_z = sun[2] * reach;
        let margin = SUN_SHADOW_CASTER_XZ_MARGIN;
        (
            [
                self.ground_xz_min[0].min(self.ground_xz_min[0] + shift_x) - margin,
                self.ground_xz_min[1].min(self.ground_xz_min[1] + shift_z) - margin,
            ],
            [
                self.ground_xz_max[0].max(self.ground_xz_max[0] + shift_x) + margin,
                self.ground_xz_max[1].max(self.ground_xz_max[1] + shift_z) + margin,
            ],
        )
    }
}

pub fn sun_shadow_focus(camera: &mandrake_view::camera::Camera) -> [f32; 3] {
    let eye = camera.eye_position();
    let dx = camera.target[0] - eye[0];
    let dy = camera.target[1] - eye[1];
    let dz = camera.target[2] - eye[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    if !dist.is_finite() || dist <= SUN_SHADOW_MAX_FOCUS_DIST || dist < 1.0e-4 {
        camera.target
    } else {
        let s = SUN_SHADOW_MAX_FOCUS_DIST / dist;
        [eye[0] + dx * s, eye[1] + dy * s, eye[2] + dz * s]
    }
}

fn sun_light_basis(sun_dir: [f32; 3]) -> ([f32; 3], [f32; 3], [f32; 3], [f32; 3]) {
    let sun_dir = normalize3(sun_dir, [0.0, 1.0, 0.0]);
    let fwd = [-sun_dir[0], -sun_dir[1], -sun_dir[2]];
    let ref_up = if sun_dir[1].abs() > 0.99 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let right = normalize3(cross3(fwd, ref_up), [1.0, 0.0, 0.0]);
    let up = cross3(right, fwd);
    (sun_dir, right, up, fwd)
}

pub fn camera_horizontal_right_xz(camera: &mandrake_view::camera::Camera) -> [f32; 2] {
    let (r, _, _) = camera.view_axes();
    let len = (r[0] * r[0] + r[2] * r[2]).sqrt();
    if len.is_finite() && len > 1.0e-5 {
        return [r[0] / len, r[2] / len];
    }
    let gr = camera.ground_right();
    let glen = (gr[0] * gr[0] + gr[2] * gr[2]).sqrt();
    if glen.is_finite() && glen > 1.0e-5 {
        [gr[0] / glen, gr[2] / glen]
    } else {
        [0.0, 0.0]
    }
}

pub fn sun_shadow_bounds_for_camera(
    camera: &mandrake_view::camera::Camera,
    viewport_aspect: f32,
    sun_dir: [f32; 3],
) -> SunShadowBounds {
    sun_shadow_bounds_inner(
        camera,
        viewport_aspect,
        sun_dir,
        None::<fn(f32, f32) -> f32>,
    )
}

pub fn sun_shadow_bounds_for_camera_with_height<F: Fn(f32, f32) -> f32>(
    camera: &mandrake_view::camera::Camera,
    viewport_aspect: f32,
    sun_dir: [f32; 3],
    ground_height: F,
) -> SunShadowBounds {
    sun_shadow_bounds_inner(camera, viewport_aspect, sun_dir, Some(ground_height))
}

fn sun_shadow_bounds_inner<F: Fn(f32, f32) -> f32>(
    camera: &mandrake_view::camera::Camera,
    viewport_aspect: f32,
    sun_dir: [f32; 3],
    ground_height: Option<F>,
) -> SunShadowBounds {
    let fallback_focus = sun_shadow_focus(camera);
    let cam_right_xz = camera_horizontal_right_xz(camera);
    let fallback = || SunShadowBounds {
        cam_right_xz,
        ..SunShadowBounds::fallback(fallback_focus)
    };
    if !viewport_aspect.is_finite() || viewport_aspect <= 1.0e-3 {
        return fallback();
    }
    let Some(inv_vp) = camera.view_proj_matrix(viewport_aspect).inverse() else {
        return fallback();
    };
    let eye = camera.eye_position();
    let ground_y = camera.target[1];
    if !eye.iter().all(|v| v.is_finite()) || !ground_y.is_finite() {
        return fallback();
    }

    const NDC_SAMPLES: [[f32; 2]; 9] = [
        [-1.0, -1.0],
        [0.0, -1.0],
        [1.0, -1.0],
        [-1.0, 0.0],
        [0.0, 0.0],
        [1.0, 0.0],
        [-1.0, 1.0],
        [0.0, 1.0],
        [1.0, 1.0],
    ];

    let mut ground_pts = [[0.0f32; 3]; 10];
    let mut pt_count = 0usize;
    for &[nx, ny] in &NDC_SAMPLES {
        let p0 = inv_vp.transform_point3([nx, ny, 0.0]);
        let p1 = inv_vp.transform_point3([nx, ny, 0.5]);
        let dir = normalize3([p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]], [0.0; 3]);
        if !dir.iter().all(|v| v.is_finite()) || dot3(dir, dir) < 0.5 {
            continue;
        }
        let dy = ground_y - eye[1];
        let pt = if dir[1].abs() > 0.02 && dy * dir[1] > 0.0 {
            let t = dy / dir[1];
            let mut dx = dir[0] * t;
            let mut dz = dir[2] * t;
            let horiz = (dx * dx + dz * dz).sqrt();
            if horiz > SUN_SHADOW_MAX_GROUND_DIST {
                let s = SUN_SHADOW_MAX_GROUND_DIST / horiz;
                dx *= s;
                dz *= s;
            }
            [eye[0] + dx, ground_y, eye[2] + dz]
        } else {
            let horiz = (dir[0] * dir[0] + dir[2] * dir[2]).sqrt();
            if horiz > 1.0e-4 {
                let s = SUN_SHADOW_MAX_GROUND_DIST / horiz;
                [eye[0] + dir[0] * s, ground_y, eye[2] + dir[2] * s]
            } else {
                [eye[0], ground_y, eye[2]]
            }
        };
        if pt.iter().all(|v| v.is_finite()) {
            ground_pts[pt_count] = pt;
            pt_count += 1;
        }
    }
    if fallback_focus.iter().all(|v| v.is_finite()) {
        ground_pts[pt_count] = [fallback_focus[0], ground_y, fallback_focus[2]];
        pt_count += 1;
    }
    if pt_count < 2 {
        return fallback();
    }

    let (_, right, up, fwd) = sun_light_basis(sun_dir);
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    let mut ground_xz_min = [f32::INFINITY; 2];
    let mut ground_xz_max = [f32::NEG_INFINITY; 2];

    for &[gx, gy, gz] in &ground_pts[..pt_count] {
        ground_xz_min[0] = ground_xz_min[0].min(gx);
        ground_xz_min[1] = ground_xz_min[1].min(gz);
        ground_xz_max[0] = ground_xz_max[0].max(gx);
        ground_xz_max[1] = ground_xz_max[1].max(gz);
        let (y_min, y_max) = match &ground_height {
            Some(sample) => {
                let h = sample(gx, gz);
                let sampled = if h.is_finite() { h } else { gy };
                (
                    gy.min(sampled) - SUN_SHADOW_HEIGHT_SAMPLE_BELOW,
                    gy.max(sampled) + SUN_SHADOW_HEIGHT_SAMPLE_ABOVE,
                )
            }
            None => (
                gy - SUN_SHADOW_VERTICAL_BELOW,
                gy + SUN_SHADOW_VERTICAL_ABOVE,
            ),
        };
        for y in [y_min, y_max] {
            let p = [gx, y, gz];
            let lx = dot3(p, right);
            let ly = dot3(p, up);
            let lz = dot3(p, fwd);
            min_x = min_x.min(lx);
            max_x = max_x.max(lx);
            min_y = min_y.min(ly);
            max_y = max_y.max(ly);
            min_z = min_z.min(lz);
            max_z = max_z.max(lz);
        }
    }

    if !min_x.is_finite() || !max_x.is_finite() || !min_y.is_finite() || !max_y.is_finite() {
        return fallback();
    }

    let quantize = |raw: f32, min_val: f32| -> f32 {
        let padded = raw * SUN_SHADOW_EXTENT_MARGIN_SCALE + SUN_SHADOW_EXTENT_MARGIN_PAD;
        ((padded / SUN_SHADOW_EXTENT_STEP).ceil() * SUN_SHADOW_EXTENT_STEP)
            .clamp(min_val, SUN_SHADOW_MAX_HALF_EXTENT)
    };
    let half_x = quantize((max_x - min_x) * 0.5, SUN_SHADOW_MIN_HALF_X);
    let half_y = quantize((max_y - min_y) * 0.5, SUN_SHADOW_MIN_HALF_Y);

    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;
    let cz = (min_z + max_z) * 0.5;
    let focus = [
        right[0] * cx + up[0] * cy + fwd[0] * cz,
        right[1] * cx + up[1] * cy + fwd[1] * cz,
        right[2] * cx + up[2] * cy + fwd[2] * cz,
    ];

    SunShadowBounds {
        focus,
        half_x,
        half_y,
        ground_xz_min,
        ground_xz_max,
        cam_right_xz,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SunShadowFrustum {
    pub light_view_proj: [[f32; 4]; 4],
    pub sun_dir: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub fwd: [f32; 3],
    pub snapped_center_xy: [f32; 2],
    pub focus_z: f32,
    pub half_x: f32,
    pub half_y: f32,
    pub back_dist: f32,
    pub forward_dist: f32,
    pub cam_right_xz: [f32; 2],
    pub map_size: u32,
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
pub(super) fn normalize3(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len = dot3(v, v).sqrt();
    if len.is_finite() && len > 1.0e-5 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        fallback
    }
}

impl SunShadowFrustum {
    pub fn build(config: &SunShadowConfig) -> Self {
        Self::build_with_map_size(config, SUN_SHADOW_MAP_SIZE)
    }

    pub fn build_with_map_size(config: &SunShadowConfig, map_size: u32) -> Self {
        let map_size = map_size.max(1);
        let (sun_dir, right, up, fwd) = sun_light_basis(config.sun_dir);

        let half_x = config.half_x.max(4.0);
        let half_y = config.half_y.max(4.0);
        let back_dist = SUN_SHADOW_BACK_DIST;
        let forward_dist = SUN_SHADOW_FORWARD_DIST;

        let texel_x = (2.0 * half_x) / map_size as f32;
        let texel_y = (2.0 * half_y) / map_size as f32;
        let fx = (dot3(config.focus, right) / texel_x).round() * texel_x;
        let fy = (dot3(config.focus, up) / texel_y).round() * texel_y;
        let fz = dot3(config.focus, fwd);

        let inv_hx = 1.0 / half_x;
        let inv_hy = 1.0 / half_y;
        let inv_d = 1.0 / (back_dist + forward_dist);

        let light_view_proj = [
            [right[0] * inv_hx, up[0] * inv_hy, fwd[0] * inv_d, 0.0],
            [right[1] * inv_hx, up[1] * inv_hy, fwd[1] * inv_d, 0.0],
            [right[2] * inv_hx, up[2] * inv_hy, fwd[2] * inv_d, 0.0],
            [-fx * inv_hx, -fy * inv_hy, (back_dist - fz) * inv_d, 1.0],
        ];

        let cam_right_xz = if config.cam_right_xz.iter().all(|v| v.is_finite()) {
            config.cam_right_xz
        } else {
            [0.0, 0.0]
        };

        Self {
            light_view_proj,
            sun_dir,
            right,
            up,
            fwd,
            snapped_center_xy: [fx, fy],
            focus_z: fz,
            half_x,
            half_y,
            back_dist,
            forward_dist,
            cam_right_xz,
            map_size,
        }
    }

    pub fn pcf_uv_radii(&self) -> [f32; 2] {
        let texel = 1.0 / self.map_size.max(1) as f32;
        let base_radius = SUN_SHADOW_PCF_RADIUS_TEXELS * texel;
        let min_half = self.half_x.min(self.half_y);
        [
            base_radius * (min_half / self.half_x),
            base_radius * (min_half / self.half_y),
        ]
    }

    pub fn uniforms(&self, config: &SunShadowConfig) -> SunShadowUniforms {
        let texel = 1.0 / self.map_size.max(1) as f32;
        let [radius_u, radius_v] = self.pcf_uv_radii();
        let softness = if config.sun_softness.is_finite() {
            config.sun_softness.clamp(0.0, 3.0)
        } else {
            DEFAULT_SUN_SOFTNESS
        };
        let depth_span = self.back_dist + self.forward_dist;
        let penumbra_scale_u = if softness > 0.0 {
            (softness * SUN_PCSS_PENUMBRA_PER_UNIT * depth_span) / (2.0 * self.half_x)
        } else {
            0.0
        };
        let min_half = self.half_x.min(self.half_y);
        let max_world_rad = SUN_PCSS_MAX_WORLD_RADIUS * softness.max(0.25);
        let max_texels = (16.0 + 10.0 * softness).min(SUN_PCSS_MAX_RADIUS_TEXELS);
        let max_uv_cap = (max_texels * texel) * (min_half / self.half_x);
        let max_penumbra_u = if softness > 0.0 {
            (max_world_rad / (2.0 * self.half_x))
                .min(max_uv_cap)
                .max(radius_u)
        } else {
            radius_u
        };
        SunShadowUniforms {
            light_view_proj: self.light_view_proj,
            sun_dir_intensity: [
                self.sun_dir[0],
                self.sun_dir[1],
                self.sun_dir[2],
                config.sun_intensity.max(0.0),
            ],
            sun_color_shadow: [
                config.sun_color[0].clamp(0.0, 1.0),
                config.sun_color[1].clamp(0.0, 1.0),
                config.sun_color[2].clamp(0.0, 1.0),
                config.sun_shadow_strength.clamp(0.0, 1.0),
            ],
            shadow_params: [1.0, texel, SUN_SHADOW_BASE_BIAS, SUN_SHADOW_SLOPE_BIAS],
            pcf_params: [radius_u, radius_v, penumbra_scale_u, max_penumbra_u],
        }
    }

    pub fn face_uniforms(&self) -> PointShadowFaceUniforms {
        PointShadowFaceUniforms {
            light_view_proj: self.light_view_proj,
            light_origin_radius: [self.sun_dir[0], self.sun_dir[1], self.sun_dir[2], 0.0],
            params: [
                self.cam_right_xz[0],
                POINT_SHADOW_ALPHA_CUTOFF,
                self.cam_right_xz[1],
                1.0,
            ],
        }
    }

    #[inline]
    pub fn intersects_aabb(&self, min: [f32; 3], max: [f32; 3]) -> bool {
        let c = [
            (min[0] + max[0]) * 0.5,
            (min[1] + max[1]) * 0.5,
            (min[2] + max[2]) * 0.5,
        ];
        let e = [
            (max[0] - min[0]) * 0.5,
            (max[1] - min[1]) * 0.5,
            (max[2] - min[2]) * 0.5,
        ];
        let rx =
            self.right[0].abs() * e[0] + self.right[1].abs() * e[1] + self.right[2].abs() * e[2];
        if (dot3(c, self.right) - self.snapped_center_xy[0]).abs() > self.half_x + rx {
            return false;
        }
        let ry = self.up[0].abs() * e[0] + self.up[1].abs() * e[1] + self.up[2].abs() * e[2];
        if (dot3(c, self.up) - self.snapped_center_xy[1]).abs() > self.half_y + ry {
            return false;
        }
        let rz = self.fwd[0].abs() * e[0] + self.fwd[1].abs() * e[1] + self.fwd[2].abs() * e[2];
        let cz = dot3(c, self.fwd);
        cz + rz >= self.focus_z - self.back_dist && cz - rz <= self.focus_z + self.forward_dist
    }

    #[inline]
    pub fn intersects_sphere(&self, center: [f32; 3], radius: f32) -> bool {
        let r = radius.max(0.0);
        if (dot3(center, self.right) - self.snapped_center_xy[0]).abs() > self.half_x + r {
            return false;
        }
        if (dot3(center, self.up) - self.snapped_center_xy[1]).abs() > self.half_y + r {
            return false;
        }
        let cz = dot3(center, self.fwd);
        cz + r >= self.focus_z - self.back_dist && cz - r <= self.focus_z + self.forward_dist
    }
}
