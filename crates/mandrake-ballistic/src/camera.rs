use core::f32::consts::TAU;

use mandrake_tag::mesh::MeshTag;
use mandrake_view::camera::{Camera, Mat4};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraMoveInput {
    pub forward: f32,
    pub right: f32,
    pub orbit_yaw: f32,
    pub zoom: f32,
    pub pitch: f32,
    pub fast: bool,
}

impl CameraMoveInput {
    pub fn is_active(&self) -> bool {
        self.forward.abs() > 1e-4
            || self.right.abs() > 1e-4
            || self.orbit_yaw.abs() > 1e-4
            || self.zoom.abs() > 1e-4
            || self.pitch.abs() > 1e-4
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorCamera {
    pub target: [f32; 3],
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub fov_y: f32,
    pub near: f32,
    pub far: f32,
}

impl EditorCamera {
    pub const MIN_DISTANCE: f32 = 2.0;
    pub const MAX_DISTANCE: f32 = 280.0;
    pub const MIN_PITCH: f32 = 0.10;
    pub const MAX_PITCH: f32 = 1.48;
    pub const DEFAULT_PITCH: f32 = 0.62;

    const BASE_PAN_SPEED: f32 = 16.0;
    const BASE_ORBIT_SPEED: f32 = 1.6;
    const BASE_ZOOM_SPEED: f32 = 22.0;
    const BASE_PITCH_SPEED: f32 = 1.1;
    const FAST_MULTIPLIER: f32 = 3.0;

    pub fn for_mesh(mesh: &MeshTag) -> Self {
        let col = f32::from(mesh.cell_width) * 0.5;
        let row = f32::from(mesh.cell_height) * 0.5;
        let ground_y = mesh.terrain_height_at(col, row);
        let span = f32::from(mesh.cell_width.max(mesh.cell_height));
        let distance = (span * 0.16).clamp(18.0, 48.0);
        Self {
            target: [0.0, ground_y, 0.0],
            distance,
            yaw: 0.0,
            pitch: Self::DEFAULT_PITCH,
            fov_y: Camera::DEFAULT_FOV_Y,
            near: 0.5,
            far: 600.0,
        }
    }

    pub fn reset_for_mesh(&mut self, mesh: &MeshTag) {
        *self = Self::for_mesh(mesh);
    }

    pub fn to_camera(&self) -> Camera {
        let mut cam = Camera::new(self.target, self.distance, self.yaw, self.pitch);
        cam.fov_y = self.fov_y;
        cam.principal_offset_y = 0.0;
        cam.near = self.near;
        cam.far = self.far;
        cam.min_distance = Self::MIN_DISTANCE;
        cam.max_distance = Self::MAX_DISTANCE;
        cam.min_pitch = Self::MIN_PITCH;
        cam.max_pitch = Self::MAX_PITCH;
        cam.distance = self.distance.clamp(Self::MIN_DISTANCE, Self::MAX_DISTANCE);
        cam.pitch = self.pitch.clamp(Self::MIN_PITCH, Self::MAX_PITCH);
        cam.yaw = self.yaw.rem_euclid(TAU);
        cam
    }

    pub fn eye_position(&self) -> [f32; 3] {
        self.to_camera().eye_position()
    }

    pub fn ground_forward(&self) -> [f32; 3] {
        [-self.yaw.sin(), 0.0, -self.yaw.cos()]
    }

    pub fn ground_right(&self) -> [f32; 3] {
        [self.yaw.cos(), 0.0, -self.yaw.sin()]
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.to_camera().view_proj_matrix(aspect.max(1e-3))
    }

    pub fn orbit(&mut self, delta_yaw: f32, delta_pitch: f32) {
        self.yaw = (self.yaw + delta_yaw).rem_euclid(TAU);
        self.pitch = (self.pitch + delta_pitch).clamp(Self::MIN_PITCH, Self::MAX_PITCH);
    }

    pub fn zoom_wheel(&mut self, scroll_y: f32) {
        if scroll_y.abs() <= 1e-6 {
            return;
        }
        let factor = (-scroll_y * 0.0025).exp();
        self.distance = (self.distance * factor).clamp(Self::MIN_DISTANCE, Self::MAX_DISTANCE);
    }

    pub fn pan_screen(
        &mut self,
        delta_px: [f32; 2],
        viewport_px: [f32; 2],
        half_extents: (f32, f32),
        ground_height: impl Fn(f32, f32) -> f32,
    ) {
        let vh = viewport_px[1].max(1.0);
        let world_per_px = (2.0 * self.distance * (self.fov_y * 0.5).tan()) / vh;
        let right = self.ground_right();
        let fwd = self.ground_forward();
        let dx = -delta_px[0] * world_per_px;
        let df = delta_px[1] * world_per_px;
        self.target[0] += right[0] * dx + fwd[0] * df;
        self.target[2] += right[2] * dx + fwd[2] * df;
        self.clamp_target_and_ground(half_extents, ground_height);
    }

    pub fn apply_keyboard(
        &mut self,
        input: &CameraMoveInput,
        dt: f32,
        half_extents: (f32, f32),
        ground_height: impl Fn(f32, f32) -> f32,
    ) -> bool {
        if !input.is_active() || dt <= 0.0 {
            return false;
        }
        let dt = dt.min(0.1);
        let speed_mul = if input.fast {
            Self::FAST_MULTIPLIER
        } else {
            1.0
        };
        let dist_scale = (self.distance / 24.0).clamp(0.35, 4.0);

        if input.orbit_yaw.abs() > 1e-4 {
            self.yaw = (self.yaw + input.orbit_yaw * Self::BASE_ORBIT_SPEED * speed_mul * dt)
                .rem_euclid(TAU);
        }
        if input.pitch.abs() > 1e-4 {
            self.pitch = (self.pitch + input.pitch * Self::BASE_PITCH_SPEED * speed_mul * dt)
                .clamp(Self::MIN_PITCH, Self::MAX_PITCH);
        }
        if input.zoom.abs() > 1e-4 {
            let delta = input.zoom * Self::BASE_ZOOM_SPEED * dist_scale * speed_mul * dt;
            self.distance = (self.distance + delta).clamp(Self::MIN_DISTANCE, Self::MAX_DISTANCE);
        }
        if input.forward.abs() > 1e-4 || input.right.abs() > 1e-4 {
            let fwd = self.ground_forward();
            let right = self.ground_right();
            let step = Self::BASE_PAN_SPEED * dist_scale * speed_mul * dt;
            self.target[0] += (fwd[0] * input.forward + right[0] * input.right) * step;
            self.target[2] += (fwd[2] * input.forward + right[2] * input.right) * step;
            self.clamp_target_and_ground(half_extents, ground_height);
        }
        true
    }

    fn clamp_target_and_ground(
        &mut self,
        half_extents: (f32, f32),
        ground_height: impl Fn(f32, f32) -> f32,
    ) {
        let margin_x = half_extents.0.max(1.0) + 8.0;
        let margin_z = half_extents.1.max(1.0) + 8.0;
        self.target[0] = self.target[0].clamp(-margin_x, margin_x);
        self.target[2] = self.target[2].clamp(-margin_z, margin_z);
        let h = ground_height(self.target[0], self.target[2]);
        if h.is_finite() {
            self.target[1] = h;
        }
    }
}

pub fn world_to_cell_coords(mesh: &MeshTag, world: [f32; 3]) -> (f32, f32) {
    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;
    (half_w - world[0], world[2] + half_d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_tag::m3::M3EditableMesh;

    #[test]
    fn camera_starts_centered_facing_north() {
        let mesh = M3EditableMesh::new_flat(2, 2).expect("flat mesh").mesh;
        let cam = EditorCamera::for_mesh(&mesh);
        assert_eq!(cam.target[0], 0.0);
        assert_eq!(cam.target[2], 0.0);
        assert_eq!(cam.yaw, 0.0);
        let fwd = cam.ground_forward();
        assert!(fwd[0].abs() < 1e-6);
        assert!(
            (fwd[2] + 1.0).abs() < 1e-6,
            "facing north must look toward -Z"
        );
        let (col, row) = world_to_cell_coords(&mesh, cam.target);
        assert!((col - 32.0).abs() < 1e-4);
        assert!((row - 32.0).abs() < 1e-4);
    }

    #[test]
    fn keyboard_controls_pan_orbit_zoom_pitch_and_fast_move() {
        let mesh = M3EditableMesh::new_flat(2, 2).expect("flat mesh").mesh;
        let mut cam = EditorCamera::for_mesh(&mesh);
        let start_z = cam.target[2];
        let start_dist = cam.distance;

        let input = CameraMoveInput {
            forward: 1.0,
            ..Default::default()
        };
        assert!(cam.apply_keyboard(&input, 0.05, (32.0, 32.0), |_, _| 0.0));
        let slow_dz = start_z - cam.target[2];
        assert!(slow_dz > 0.0, "W must move north (-Z)");

        let mut fast_cam = EditorCamera::for_mesh(&mesh);
        let fast_input = CameraMoveInput {
            forward: 1.0,
            fast: true,
            ..Default::default()
        };
        fast_cam.apply_keyboard(&fast_input, 0.05, (32.0, 32.0), |_, _| 0.0);
        let fast_dz = start_z - fast_cam.target[2];
        assert!(
            (fast_dz / slow_dz - EditorCamera::FAST_MULTIPLIER).abs() < 1e-4,
            "Shift must scale speed by 3x"
        );

        let orbit_zoom_pitch = CameraMoveInput {
            orbit_yaw: 1.0,
            zoom: -1.0,
            pitch: 1.0,
            ..Default::default()
        };
        let prev_pitch = cam.pitch;
        cam.apply_keyboard(&orbit_zoom_pitch, 0.1, (32.0, 32.0), |_, _| 0.0);
        assert!(cam.yaw > 0.0);
        assert!(cam.distance < start_dist);
        assert!(cam.pitch > prev_pitch);
    }

    #[test]
    fn mouse_orbit_pan_and_wheel_respect_clamps() {
        let mesh = M3EditableMesh::new_flat(2, 2).expect("flat mesh").mesh;
        let mut cam = EditorCamera::for_mesh(&mesh);

        cam.orbit(-0.5, 10.0);
        assert_eq!(cam.pitch, EditorCamera::MAX_PITCH);
        assert!(cam.yaw >= 0.0 && cam.yaw < TAU);

        cam.orbit(0.0, -10.0);
        assert_eq!(cam.pitch, EditorCamera::MIN_PITCH);

        let d0 = cam.distance;
        cam.zoom_wheel(120.0);
        assert!(cam.distance < d0);
        for _ in 0..100 {
            cam.zoom_wheel(500.0);
        }
        assert_eq!(cam.distance, EditorCamera::MIN_DISTANCE);

        let prev_x = cam.target[0];
        cam.pan_screen([20.0, 0.0], [800.0, 600.0], (32.0, 32.0), |_, _| 1.5);
        assert_ne!(cam.target[0], prev_x);
        assert_eq!(cam.target[1], 1.5);
    }
}
