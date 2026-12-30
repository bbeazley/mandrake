//! Touch input the page's touch overlay hands the game directly, where pressing keys would not do:
//! a two-finger camera drag that keeps the ground under the fingers and then orbits to face the
//! way the camera travelled, and a lasso the band selection uses in place of its rectangle.
//!
//! The page calls [`camera_touch`] and [`set_lasso`] (through `mandrake-web`); the game reads
//! them once a tick. Screen points are the window's physical pixels, as winit's cursor is.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// The two-finger drag as the page reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CameraInput {
    /// The fingers' midpoint while they are down.
    at: Option<(f32, f32)>,
    /// Bumped by each new drag, so a lift and a new touch between two ticks are both seen.
    drag: u32,
    /// How the last drag ended: orbit to face the way it went, or not.
    ended: Option<(u32, bool)>,
}

static CAMERA: Mutex<CameraInput> = Mutex::new(CameraInput {
    at: None,
    drag: 0,
    ended: None,
});
static LASSO: Mutex<Option<Vec<(i16, i16)>>> = Mutex::new(None);
static GESTURE_DRAG: AtomicBool = AtomicBool::new(false);
/// What lifting the fingers now would do: `None` with no drag, else the orbit it would make
/// (0 for none).
static PREVIEW: Mutex<Option<f32>> = Mutex::new(None);

/// Whether the press the page is about to send is a finger's: a finger's drag from the ground
/// with units selected is a gesture (move there, facing the way it went), however slowly it is
/// drawn; Myth's mouse turns a slow drag into a band, which a finger can only draw as a lasso.
pub fn set_gesture_drag(finger: bool) {
    GESTURE_DRAG.store(finger, Ordering::Relaxed);
}

pub(crate) fn gesture_drag() -> bool {
    GESTURE_DRAG.load(Ordering::Relaxed)
}

/// The two-finger drag's preview for the page to draw: [0, 0] with no drag; [1, turn] for a drag
/// that, ended now, orbits by `turn` radians (left is positive; 0 for none).
pub fn camera_preview() -> [f32; 2] {
    match PREVIEW.lock().ok().and_then(|p| *p) {
        Some(turn) => [1.0, turn],
        None => [0.0, 0.0],
    }
}

fn set_preview(p: Option<f32>) {
    if let Ok(mut v) = PREVIEW.lock() {
        *v = p;
    }
}

/// phase 0: the fingers are at (x, y) (the first call starts a drag); 1: they lifted, face the
/// way the camera went; 2: they lifted (or became another gesture), stay as it is.
pub fn camera_touch(phase: u8, x: f32, y: f32) {
    let Ok(mut c) = CAMERA.lock() else { return };
    match phase {
        0 => {
            if c.at.is_none() {
                c.drag = c.drag.wrapping_add(1);
            }
            c.at = Some((x, y));
        }
        _ => {
            if c.at.take().is_some() {
                c.ended = Some((c.drag, phase == 1));
            }
        }
    }
}

/// The lasso being drawn, as x, y pairs; fewer than three points clears it.
pub fn set_lasso(points: &[f32]) {
    let poly: Vec<(i16, i16)> = points
        .chunks_exact(2)
        .map(|p| (p[0].round() as i16, p[1].round() as i16))
        .collect();
    if let Ok(mut l) = LASSO.lock() {
        *l = (poly.len() >= 3).then_some(poly);
    }
}

pub(crate) fn lasso() -> Option<Vec<(i16, i16)>> {
    LASSO.lock().ok().and_then(|l| l.clone())
}

/// The band that used the lasso has ended: the next band is a rectangle until the page says.
pub(crate) fn clear_lasso() {
    if let Ok(mut l) = LASSO.lock() {
        *l = None;
    }
}

/// Is `p` inside `poly` (even-odd rule; the polygon closes itself)?
pub(crate) fn polygon_contains(poly: &[(i16, i16)], p: (f32, f32)) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let (ax, ay) = (f32::from(poly[i].0), f32::from(poly[i].1));
        let (bx, by) = (f32::from(poly[(i + n - 1) % n].0), f32::from(poly[(i + n - 1) % n].1));
        if (ay > p.1) != (by > p.1) && p.0 < (bx - ax) * (p.1 - ay) / (by - ay) + ax {
            inside = !inside;
        }
    }
    inside
}

pub(crate) fn polygon_bounds(poly: &[(i16, i16)]) -> mandrake_view::selection::PixelRect {
    let (mut l, mut t, mut r, mut b) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for &(x, y) in poly {
        l = l.min(i32::from(x));
        t = t.min(i32::from(y));
        r = r.max(i32::from(x));
        b = b.max(i32::from(y));
    }
    mandrake_view::selection::PixelRect::new(l, t, r, b)
}

// A drag shorter than this (world units, a cell is one) only pans.
const FACE_MIN_TRAVEL: f32 = 1.5;
// Travel more than this far behind the camera only pans: turning round would lose the view.
const FACE_MAX_TURN: f32 = 150.0 * core::f32::consts::PI / 180.0;
const FACE_MIN_TURN: f32 = 8.0 * core::f32::consts::PI / 180.0;
// The orbit eases in: this share of what is left each tick, at most the cap.
const FACE_EASE: f32 = 0.22;
const FACE_MAX_STEP: f32 = 0.14;
const FACE_DONE: f32 = 0.004;
// One shift moves at most this far, so the map's edges hold it (they are checked a cell ahead).
const PAN_MAX_STEP: f32 = 0.5;

/// What one tick of the touch camera does with the camera, given by the game.
pub(crate) trait TouchCameraHost {
    /// The ground (x, z) under a screen point, with the camera where it is now.
    fn ground_at(&self, at: (f32, f32)) -> Option<[f32; 2]>;
    /// Where the camera is (x, z) and which way it faces.
    fn position(&self) -> ([f32; 2], f32);
    /// Moves the camera by (dx, dz) and orbits it by `orbit` radians (left is positive), within the
    /// map's limits.
    fn shift(&mut self, dx: f32, dz: f32, orbit: f32);
}

/// The game's side of the touch camera: the drag being followed and the orbit after it.
static GAME: Mutex<TouchCamera> = Mutex::new(TouchCamera::new());

/// One tick of the touch camera for the game's camera.
pub(crate) fn step_camera(host: &mut dyn TouchCameraHost) {
    if let Ok(mut t) = GAME.lock() {
        t.step(host);
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TouchCamera {
    drag: u32,
    anchor: Option<[f32; 2]>,
    start: Option<[f32; 2]>,
    orbit_left: f32,
}

impl TouchCamera {
    const fn new() -> Self {
        Self { drag: 0, anchor: None, start: None, orbit_left: 0.0 }
    }

    #[cfg(test)]
    fn busy(&self) -> bool {
        self.anchor.is_some() || self.orbit_left != 0.0
    }

    fn step(&mut self, host: &mut dyn TouchCameraHost) {
        let input = CAMERA.lock().map(|c| *c).unwrap_or_default();
        self.step_with(input, host);
        set_preview(self.preview(host));
    }

    /// The orbit lifting the fingers now would make, while a drag is followed.
    fn preview(&self, host: &dyn TouchCameraHost) -> Option<f32> {
        let start = self.start?;
        self.anchor?;
        let (now, yaw) = host.position();
        Some(facing_turn(start, now, yaw).unwrap_or(0.0))
    }

    fn step_with(&mut self, input: CameraInput, host: &mut dyn TouchCameraHost) {
        if let Some((drag, face)) = input.ended
            && drag == self.drag
            && self.start.is_some()
            && (input.at.is_none() || input.drag != drag)
        {
            self.finish(face, host);
        }
        let Some(at) = input.at else {
            self.anchor = None;
            self.step_orbit(host);
            return;
        };
        if input.drag != self.drag {
            // A new drag: what the fingers touch is what they hold.
            self.drag = input.drag;
            self.orbit_left = 0.0;
            self.anchor = host.ground_at(at);
            self.start = Some(host.position().0);
            return;
        }
        let Some(anchor) = self.anchor else {
            self.anchor = host.ground_at(at);
            return;
        };
        let Some(ground) = host.ground_at(at) else { return };
        let (mut dx, mut dz) = (anchor[0] - ground[0], anchor[1] - ground[1]);
        let steps = (dx.abs().max(dz.abs()) / PAN_MAX_STEP).ceil().max(1.0);
        (dx, dz) = (dx / steps, dz / steps);
        for _ in 0..steps as u32 {
            host.shift(dx, dz, 0.0);
        }
    }

    fn finish(&mut self, face: bool, host: &mut dyn TouchCameraHost) {
        let start = self.start.take();
        self.anchor = None;
        if !face {
            return;
        }
        let Some(start) = start else { return };
        let (now, yaw) = host.position();
        if let Some(turn) = facing_turn(start, now, yaw) {
            self.orbit_left = turn;
        }
    }

    fn step_orbit(&mut self, host: &mut dyn TouchCameraHost) {
        if self.orbit_left == 0.0 {
            return;
        }
        let left = self.orbit_left;
        let step = if left.abs() <= FACE_DONE {
            left
        } else {
            (left * FACE_EASE).clamp(-FACE_MAX_STEP, FACE_MAX_STEP)
        };
        let step = if step.abs() < FACE_DONE { FACE_DONE.copysign(left) } else { step };
        let step = if step.abs() > left.abs() { left } else { step };
        host.shift(0.0, 0.0, step);
        self.orbit_left = left - step;
        if self.orbit_left.abs() < 1e-4 {
            self.orbit_left = 0.0;
        }
    }
}

/// The orbit that turns a camera at `now` facing `yaw` to face the way it came from `start`,
/// if the drag earns one.
fn facing_turn(start: [f32; 2], now: [f32; 2], yaw: f32) -> Option<f32> {
    let (tx, tz) = (now[0] - start[0], now[1] - start[1]);
    if tx.hypot(tz) < FACE_MIN_TRAVEL {
        return None;
    }
    // The camera faces [-sin(yaw), -cos(yaw)].
    let turn = wrap_angle((-tx).atan2(-tz) - yaw);
    (FACE_MIN_TURN..=FACE_MAX_TURN).contains(&turn.abs()).then_some(turn)
}

fn wrap_angle(a: f32) -> f32 {
    use core::f32::consts::{PI, TAU};
    let a = a.rem_euclid(TAU);
    if a > PI { a - TAU } else { a }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera looking straight down: the ground under a screen point is the camera's position
    /// plus the point's offset from the screen's middle, a pixel a hundredth of a cell.
    struct Flat {
        pos: [f32; 2],
        yaw: f32,
    }

    impl TouchCameraHost for Flat {
        fn ground_at(&self, at: (f32, f32)) -> Option<[f32; 2]> {
            let (ox, oz) = ((at.0 - 500.0) / 100.0, (at.1 - 500.0) / 100.0);
            // Screen right is the camera's right, screen down its back.
            let f = [-self.yaw.sin(), -self.yaw.cos()];
            let r = [self.yaw.cos(), -self.yaw.sin()];
            Some([
                self.pos[0] + r[0] * ox - f[0] * oz,
                self.pos[1] + r[1] * ox - f[1] * oz,
            ])
        }
        fn position(&self) -> ([f32; 2], f32) {
            (self.pos, self.yaw)
        }
        fn shift(&mut self, dx: f32, dz: f32, orbit: f32) {
            self.pos[0] += dx;
            self.pos[1] += dz;
            self.yaw += orbit;
        }
    }

    fn at(drag: u32, x: f32, y: f32) -> CameraInput {
        CameraInput { at: Some((x, y)), drag, ended: None }
    }

    #[test]
    fn the_ground_stays_under_the_fingers() {
        let mut host = Flat { pos: [10.0, 10.0], yaw: 0.0 };
        let mut t = TouchCamera::default();
        t.step_with(at(1, 500.0, 500.0), &mut host);
        let held = host.ground_at((500.0, 500.0)).unwrap();
        t.step_with(at(1, 300.0, 700.0), &mut host);
        let now = host.ground_at((300.0, 700.0)).unwrap();
        assert!((held[0] - now[0]).abs() < 1e-4 && (held[1] - now[1]).abs() < 1e-4);
        // Dragging the ground left and down moves the camera right and forward.
        assert!((host.pos[0] - 12.0).abs() < 1e-4 && (host.pos[1] - 8.0).abs() < 1e-4, "{:?}", host.pos);
    }

    #[test]
    fn lifting_orbits_to_face_the_way_it_went() {
        let mut host = Flat { pos: [0.0, 0.0], yaw: 0.0 };
        let mut t = TouchCamera::default();
        t.step_with(at(1, 500.0, 500.0), &mut host);
        // Pull the ground left: the camera goes right (+x).
        t.step_with(at(1, 200.0, 500.0), &mut host);
        assert!(host.pos[0] > 2.9);
        // The preview shows the turn to the right (negative) before the lift.
        let turn = t.preview(&host).expect("a drag is followed");
        assert!((turn + core::f32::consts::FRAC_PI_2).abs() < 1e-3, "{turn}");
        let end = CameraInput { at: None, drag: 1, ended: Some((1, true)) };
        for _ in 0..60 {
            t.step_with(end, &mut host);
        }
        assert!(!t.busy());
        assert_eq!(t.preview(&host), None);
        // Facing +x is yaw -pi/2.
        assert!((wrap_angle(host.yaw) + core::f32::consts::FRAC_PI_2).abs() < 1e-3, "{}", host.yaw);
    }

    #[test]
    fn short_or_backward_drags_only_pan() {
        let mut host = Flat { pos: [0.0, 0.0], yaw: 0.0 };
        let mut t = TouchCamera::default();
        t.step_with(at(1, 500.0, 500.0), &mut host);
        t.step_with(at(1, 500.0, 300.0), &mut host); // pull the ground up: the camera backs off
        let end = CameraInput { at: None, drag: 1, ended: Some((1, true)) };
        t.step_with(end, &mut host);
        assert!(!t.busy() && host.yaw == 0.0);

        t.step_with(at(2, 500.0, 500.0), &mut host);
        t.step_with(at(2, 450.0, 500.0), &mut host);
        t.step_with(CameraInput { at: None, drag: 2, ended: Some((2, true)) }, &mut host);
        assert!(!t.busy() && host.yaw == 0.0);
    }

    #[test]
    fn a_new_drag_stops_the_orbit() {
        let mut host = Flat { pos: [0.0, 0.0], yaw: 0.0 };
        let mut t = TouchCamera::default();
        t.step_with(at(1, 500.0, 500.0), &mut host);
        t.step_with(at(1, 100.0, 500.0), &mut host);
        t.step_with(CameraInput { at: None, drag: 1, ended: Some((1, true)) }, &mut host);
        assert!(t.busy());
        t.step_with(CameraInput { at: Some((500.0, 500.0)), drag: 2, ended: Some((1, true)) }, &mut host);
        let yaw = host.yaw;
        t.step_with(at(2, 500.0, 500.0), &mut host);
        assert_eq!(host.yaw, yaw);
    }

    #[test]
    fn polygon_tests() {
        let square = [(0, 0), (10, 0), (10, 10), (0, 10)];
        assert!(polygon_contains(&square, (5.0, 5.0)));
        assert!(!polygon_contains(&square, (15.0, 5.0)));
        let b = polygon_bounds(&square);
        assert_eq!((b.left, b.top, b.right, b.bottom), (0, 0, 10, 10));
    }
}
