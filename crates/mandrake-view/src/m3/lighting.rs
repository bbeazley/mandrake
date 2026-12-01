use mandrake_tag::m3::{GlliTag, LoliTag};

use super::math::{vec3_dot, vec3_normalize};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct M3GlobalLight {
    pub shadow_color: [f32; 3],
    pub ambient_color: [f32; 3],
    pub sun_color: [f32; 3],
    pub fill_color: [f32; 3],
    pub sun_dir: [f32; 3],
    pub fill_dir: [f32; 3],
}

impl Default for M3GlobalLight {
    fn default() -> Self {
        Self {
            shadow_color: [0.1, 0.1, 0.1],
            ambient_color: [0.35, 0.35, 0.35],
            sun_color: [0.85, 0.85, 0.8],
            fill_color: [0.2, 0.25, 0.3],
            sun_dir: [0.4, 0.8, 0.44],
            fill_dir: [-0.4, 0.5, -0.76],
        }
    }
}

impl M3GlobalLight {
    pub fn from_glli(glli: &GlliTag) -> Self {
        let rgb = |c: [u16; 4]| {
            [
                f32::from(c[0]) / 65535.0,
                f32::from(c[1]) / 65535.0,
                f32::from(c[2]) / 65535.0,
            ]
        };
        let sun_from_fixed = |x: i32, y: i32, z: i32| {
            let vx = (x as f32) / 65536.0;
            let vy = (y as f32) / 65536.0;
            let vz = (z as f32) / 65536.0;
            // Convert Myth III Z-up sun vector into Y-up client space (x = half_w - col),
            // flipping if Z-up points downward so the sun shines from above.
            let sign = if vz > 0.0 { 1.0 } else { -1.0 };
            let n = vec3_normalize([-vx * sign, vz * sign, vy * sign]);
            if n == [0.0, 0.0, 0.0] {
                [0.0, 1.0, 0.0]
            } else {
                n
            }
        };
        let fill_from_fixed = |x: i32, y: i32, z: i32| {
            // Convert Myth III Z-up light-travel vector into Y-up direction toward the fill light.
            let n = vec3_normalize([
                (x as f32) / 65536.0,
                -(z as f32) / 65536.0,
                -(y as f32) / 65536.0,
            ]);
            if n == [0.0, 0.0, 0.0] {
                [0.0, -1.0, 0.0]
            } else {
                n
            }
        };
        Self {
            shadow_color: rgb(glli.colors[0]),
            ambient_color: rgb(glli.colors[1]),
            sun_color: rgb(glli.colors[2]),
            fill_color: rgb(glli.colors[3]),
            sun_dir: sun_from_fixed(glli.vectors[0], glli.vectors[1], glli.vectors[2]),
            fill_dir: fill_from_fixed(glli.vectors[3], glli.vectors[4], glli.vectors[5]),
        }
    }

    pub(super) fn shade_unit_normal_with_dirs(
        &self,
        n: [f32; 3],
        l1: [f32; 3],
        l2: [f32; 3],
    ) -> [f32; 3] {
        let ndl1 = vec3_dot(n, l1).max(0.0);
        let ndl2 = vec3_dot(n, l2).max(0.0);
        [
            (self.ambient_color[0] + self.sun_color[0] * ndl1 + self.fill_color[0] * ndl2)
                .clamp(0.0, 1.0),
            (self.ambient_color[1] + self.sun_color[1] * ndl1 + self.fill_color[1] * ndl2)
                .clamp(0.0, 1.0),
            (self.ambient_color[2] + self.sun_color[2] * ndl1 + self.fill_color[2] * ndl2)
                .clamp(0.0, 1.0),
        ]
    }

    pub fn shade_normal(&self, normal: [f32; 3]) -> [f32; 3] {
        self.shade_unit_normal_with_dirs(
            vec3_normalize(normal),
            vec3_normalize(self.sun_dir),
            vec3_normalize(self.fill_dir),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct M3LocalLightParams {
    pub radius_cells: f32,
    pub color: [f32; 3],
    pub intensity: f32,
}

impl M3LocalLightParams {
    pub fn from_loli(loli: &LoliTag) -> Self {
        let radius_cells = (f32::from(loli.words[3]) / 512.0).max(0.5);
        let color = [
            f32::from(loli.words[4]) / 65535.0,
            f32::from(loli.words[5]) / 65535.0,
            f32::from(loli.words[6]) / 65535.0,
        ];
        Self {
            radius_cells,
            color,
            intensity: 1.0,
        }
    }
}
