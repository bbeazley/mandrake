//! Touch input the page's touch overlay hands the game directly, where pressing keys would not do:
//! a two-finger camera drag that keeps the ground under the fingers and then orbits to face the
//! way the camera travelled, and a lasso the band selection uses in place of its rectangle.
//!
//! A thumb stick ([`set_pan`]) pans the camera at a speed with how far it is pushed, and the page
//! offers the teammates units can be detached to as big buttons ([`detach_choices`]).
//! A quick drag carries on a little after the fingers lift (momentum), and [`set_follow`] keeps
//! the camera on the units selected when it was turned on, where they are on the screen (a drag
//! while following moves where that is).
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
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[x, y]| (x.round() as i16, y.round() as i16))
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
        let (bx, by) = (
            f32::from(poly[(i + n - 1) % n].0),
            f32::from(poly[(i + n - 1) % n].1),
        );
        if (ay > p.1) != (by > p.1) && p.0 < (bx - ax) * (p.1 - ay) / (by - ay) + ax {
            inside = !inside;
        }
    }
    inside
}

pub(crate) fn polygon_bounds(poly: &[(i16, i16)]) -> mandrake_view::selection::PixelRect {
    if poly.is_empty() {
        return mandrake_view::selection::PixelRect::new(0, 0, 0, 0);
    }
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
// Momentum: the camera's speed over the last ticks of a drag, in world units a tick, carries on
// when the fingers lift, slowing by FLING_FRICTION a tick. Slower than FLING_MIN is no fling.
const FLING_SAMPLES: usize = 3;
const FLING_MIN: f32 = 0.12;
const FLING_MAX: f32 = 2.5;
const FLING_FRICTION: f32 = 0.9;
const FLING_STOP: f32 = 0.02;
// Following eases toward where the units should be: this share of the way each tick, at most
// FOLLOW_MAX_STEP.
const FOLLOW_EASE: f32 = 0.3;
const FOLLOW_MAX_STEP: f32 = 2.0;
const FOLLOW_CLOSE: f32 = 0.005;
// The thumb stick pushed all the way pans this far a tick (world units); the speed goes with the
// square of the push, so a small push is a fine adjustment.
const STICK_SPEED: f32 = 0.9;

static PAN: Mutex<[f32; 2]> = Mutex::new([0.0; 2]);
static DETACH: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The thumb stick: (x, y) from -1 to 1, right and down the screen; (0, 0) when it is let go.
pub fn set_pan(x: f32, y: f32) {
    if let Ok(mut p) = PAN.lock() {
        *p = [x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0)];
    }
}

/// While the game asks which teammate to detach the selected units to, their names, in the order
/// the number keys pick them (1 the first); a name is empty for one who cannot take them. Empty
/// otherwise.
pub fn detach_choices() -> Vec<String> {
    DETACH.lock().map(|d| d.clone()).unwrap_or_default()
}

pub(crate) fn set_detach_choices(names: Vec<String>) {
    if let Ok(mut d) = DETACH.lock()
        && *d != names
    {
        *d = names;
    }
}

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
    /// How far the camera went in each of the last ticks of the drag, newest last.
    recent: [[f32; 2]; FLING_SAMPLES],
    /// The momentum after a drag, world units a tick.
    fling: [f32; 2],
}

impl TouchCamera {
    const fn new() -> Self {
        Self {
            drag: 0,
            anchor: None,
            start: None,
            orbit_left: 0.0,
            recent: [[0.0; 2]; FLING_SAMPLES],
            fling: [0.0; 2],
        }
    }

    /// Is the camera the fingers' (held, or still moving or turning after them)?
    fn busy(&self) -> bool {
        self.anchor.is_some() || self.orbit_left != 0.0 || self.fling != [0.0; 2]
    }

    fn note_travel(&mut self, d: [f32; 2]) {
        self.recent.rotate_left(1);
        self.recent[FLING_SAMPLES - 1] = d;
    }

    fn step(&mut self, host: &mut dyn TouchCameraHost) {
        let input = CAMERA.lock().map(|c| *c).unwrap_or_default();
        self.step_with(input, host);
        let stick = PAN.lock().map(|p| *p).unwrap_or_default();
        self.step_stick(stick, host);
        set_preview(self.preview(host));
    }

    /// The thumb stick, unless the fingers hold the ground.
    fn step_stick(&mut self, [x, y]: [f32; 2], host: &mut dyn TouchCameraHost) {
        let push = x.hypot(y).min(1.0);
        if push < 1e-3 || self.anchor.is_some() {
            return;
        }
        self.fling = [0.0; 2];
        let speed = STICK_SPEED * push;
        let (_, yaw) = host.position();
        let d = from_camera([x * speed, -y * speed], yaw);
        pan(host, d[0], d[1]);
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
            self.step_fling(host);
            self.step_orbit(host);
            return;
        };
        if input.drag != self.drag {
            // A new drag: what the fingers touch is what they hold, and it catches the camera.
            self.drag = input.drag;
            self.orbit_left = 0.0;
            self.fling = [0.0; 2];
            self.recent = [[0.0; 2]; FLING_SAMPLES];
            self.anchor = host.ground_at(at);
            self.start = Some(host.position().0);
            return;
        }
        let Some(anchor) = self.anchor else {
            self.anchor = host.ground_at(at);
            return;
        };
        let Some(ground) = host.ground_at(at) else {
            self.note_travel([0.0; 2]);
            return;
        };
        let before = host.position().0;
        pan(host, anchor[0] - ground[0], anchor[1] - ground[1]);
        let after = host.position().0;
        self.note_travel([after[0] - before[0], after[1] - before[1]]);
    }

    fn finish(&mut self, face: bool, host: &mut dyn TouchCameraHost) {
        let start = self.start.take();
        self.anchor = None;
        let recent = core::mem::take(&mut self.recent);
        if !face {
            return;
        }
        if !following() {
            let n = FLING_SAMPLES as f32;
            let v = recent
                .iter()
                .fold([0.0, 0.0], |a, d| [a[0] + d[0] / n, a[1] + d[1] / n]);
            let speed = v[0].hypot(v[1]);
            if speed >= FLING_MIN {
                let k = speed.min(FLING_MAX) / speed;
                self.fling = [v[0] * k, v[1] * k];
            }
        }
        let Some(start) = start else { return };
        if following() {
            // The drag placed the units on the screen: turning would move them off the spot.
            return;
        }
        let (now, yaw) = host.position();
        if let Some(turn) = facing_turn(start, now, yaw) {
            self.orbit_left = turn;
        }
    }

    fn step_fling(&mut self, host: &mut dyn TouchCameraHost) {
        if self.fling == [0.0; 2] {
            return;
        }
        let [vx, vz] = self.fling;
        let before = host.position().0;
        pan(host, vx, vz);
        let after = host.position().0;
        let went = (after[0] - before[0]).hypot(after[1] - before[1]);
        let speed = vx.hypot(vz) * FLING_FRICTION;
        // Stopped by the map's edge, or slowed to nothing.
        if went < vx.hypot(vz) * 0.5 || speed < FLING_STOP {
            self.fling = [0.0; 2];
        } else {
            self.fling = [vx * FLING_FRICTION, vz * FLING_FRICTION];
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
        let step = if step.abs() < FACE_DONE {
            FACE_DONE.copysign(left)
        } else {
            step
        };
        let step = if step.abs() > left.abs() { left } else { step };
        host.shift(0.0, 0.0, step);
        self.orbit_left = left - step;
        if self.orbit_left.abs() < 1e-4 {
            self.orbit_left = 0.0;
        }
    }
}

/// Moves the camera by (dx, dz) in steps the map's edges can hold.
fn pan(host: &mut dyn TouchCameraHost, dx: f32, dz: f32) {
    let steps = (dx.abs().max(dz.abs()) / PAN_MAX_STEP).ceil().max(1.0);
    let (dx, dz) = (dx / steps, dz / steps);
    for _ in 0..steps as u32 {
        host.shift(dx, dz, 0.0);
    }
}

// --- Following units ---

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct FollowRequest {
    on: bool,
    /// Bumped by each turning on, so the units are taken again.
    started: u32,
}

static FOLLOW_REQUEST: Mutex<FollowRequest> = Mutex::new(FollowRequest {
    on: false,
    started: 0,
});
static FOLLOWING: AtomicBool = AtomicBool::new(false);
static FOLLOW: Mutex<Follow> = Mutex::new(Follow::new());

/// Turns following on (the units selected now, where they are on the screen now) or off.
pub fn set_follow(on: bool) {
    if let Ok(mut r) = FOLLOW_REQUEST.lock() {
        r.on = on;
        if on {
            r.started = r.started.wrapping_add(1);
        }
    }
    // Shown at once, before a tick has taken the units (a paused game has none).
    FOLLOWING.store(on, Ordering::Relaxed);
}

/// Is the camera following units? It stops by itself when they are all gone, or nothing was
/// selected.
pub fn following() -> bool {
    FOLLOWING.load(Ordering::Relaxed)
}

/// Clears all touch input state, for a new game or reconnect.
pub fn reset() {
    if let Ok(mut c) = CAMERA.lock() {
        *c = CameraInput::default();
    }
    if let Ok(mut l) = LASSO.lock() {
        *l = None;
    }
    GESTURE_DRAG.store(false, Ordering::Relaxed);
    set_preview(None);
    if let Ok(mut p) = PAN.lock() {
        *p = [0.0; 2];
    }
    if let Ok(mut d) = DETACH.lock() {
        d.clear();
    }
    if let Ok(mut t) = GAME.lock() {
        *t = TouchCamera::new();
    }
    if let Ok(mut r) = FOLLOW_REQUEST.lock() {
        *r = FollowRequest::default();
    }
    FOLLOWING.store(false, Ordering::Relaxed);
    if let Ok(mut f) = FOLLOW.lock() {
        *f = Follow::new();
    }
}

/// One tick of following, after the camera's other movement: `selection` is what is selected
/// (taken when following starts), `focus` where the followed units are on the ground (x, z),
/// dropping any that are gone; `None` when none are left.
pub(crate) fn step_follow(
    host: &mut dyn TouchCameraHost,
    selection: &[u32],
    focus: &mut dyn FnMut(&mut Vec<u32>) -> Option<[f32; 2]>,
) {
    let request = FOLLOW_REQUEST.lock().map(|r| *r).unwrap_or_default();
    let busy = GAME.lock().is_ok_and(|t| t.busy());
    let Ok(mut f) = FOLLOW.lock() else { return };
    let on = f.step_with(request, selection, focus, busy, host);
    FOLLOWING.store(on, Ordering::Relaxed);
    if request.on
        && !on
        && let Ok(mut r) = FOLLOW_REQUEST.lock()
        && r.started == request.started
    {
        r.on = false;
    }
}

/// Units renamed by the game (`(old, new)`), as the selection follows them.
pub(crate) fn follow_renamed(renamed: &[(u32, u32)]) {
    if let Ok(mut f) = FOLLOW.lock() {
        crate::unit_anim::follow_renamed(&mut f.units, renamed);
    }
}

#[derive(Clone, Debug, Default)]
struct Follow {
    started: u32,
    units: Vec<u32>,
    /// Where the camera is from the units, across and along the way it faces.
    offset: Option<[f32; 2]>,
    /// Where following left the camera last tick: anything else moved it since.
    left: Option<([f32; 2], f32)>,
}

impl Follow {
    const fn new() -> Self {
        Self {
            started: 0,
            units: Vec::new(),
            offset: None,
            left: None,
        }
    }

    fn stop(&mut self) -> bool {
        self.units.clear();
        self.offset = None;
        self.left = None;
        false
    }

    /// Whether it is still following.
    fn step_with(
        &mut self,
        request: FollowRequest,
        selection: &[u32],
        focus: &mut dyn FnMut(&mut Vec<u32>) -> Option<[f32; 2]>,
        camera_busy: bool,
        host: &mut dyn TouchCameraHost,
    ) -> bool {
        if !request.on {
            return self.stop();
        }
        if request.started != self.started {
            self.started = request.started;
            self.units = selection.to_vec();
            self.offset = None;
            self.left = None;
        }
        if self.units.is_empty() {
            return self.stop();
        }
        let Some(unit) = focus(&mut self.units) else {
            return self.stop();
        };
        let (pos, yaw) = host.position();
        let moved = self.left.is_some_and(|(p, y)| {
            (p[0] - pos[0]).abs() > 1e-4 || (p[1] - pos[1]).abs() > 1e-4 || (y - yaw).abs() > 1e-5
        });
        if self.offset.is_none() || moved || camera_busy {
            // Where the player put the camera, the units stay.
            self.offset = Some(to_camera([pos[0] - unit[0], pos[1] - unit[1]], yaw));
            self.left = Some((pos, yaw));
            return true;
        }
        let o = from_camera(self.offset.unwrap_or_default(), yaw);
        let (dx, dz) = (unit[0] + o[0] - pos[0], unit[1] + o[1] - pos[1]);
        let d = dx.hypot(dz);
        if d > FOLLOW_CLOSE {
            let step = (d * FOLLOW_EASE)
                .max(FOLLOW_CLOSE.min(d))
                .min(FOLLOW_MAX_STEP);
            pan(host, dx / d * step, dz / d * step);
        }
        self.left = Some(host.position());
        true
    }
}

/// A ground offset as (across, along) the way a camera facing `yaw` looks.
fn to_camera(v: [f32; 2], yaw: f32) -> [f32; 2] {
    let (f, r) = ([-yaw.sin(), -yaw.cos()], [yaw.cos(), -yaw.sin()]);
    [v[0] * r[0] + v[1] * r[1], v[0] * f[0] + v[1] * f[1]]
}

fn from_camera(o: [f32; 2], yaw: f32) -> [f32; 2] {
    let (f, r) = ([-yaw.sin(), -yaw.cos()], [yaw.cos(), -yaw.sin()]);
    [r[0] * o[0] + f[0] * o[1], r[1] * o[0] + f[1] * o[1]]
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
    (FACE_MIN_TURN..=FACE_MAX_TURN)
        .contains(&turn.abs())
        .then_some(turn)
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
        CameraInput {
            at: Some((x, y)),
            drag,
            ended: None,
        }
    }

    #[test]
    fn the_ground_stays_under_the_fingers() {
        let mut host = Flat {
            pos: [10.0, 10.0],
            yaw: 0.0,
        };
        let mut t = TouchCamera::default();
        t.step_with(at(1, 500.0, 500.0), &mut host);
        let held = host.ground_at((500.0, 500.0)).unwrap();
        t.step_with(at(1, 300.0, 700.0), &mut host);
        let now = host.ground_at((300.0, 700.0)).unwrap();
        assert!((held[0] - now[0]).abs() < 1e-4 && (held[1] - now[1]).abs() < 1e-4);
        // Dragging the ground left and down moves the camera right and forward.
        assert!(
            (host.pos[0] - 12.0).abs() < 1e-4 && (host.pos[1] - 8.0).abs() < 1e-4,
            "{:?}",
            host.pos
        );
    }

    #[test]
    fn lifting_orbits_to_face_the_way_it_went() {
        let mut host = Flat {
            pos: [0.0, 0.0],
            yaw: 0.0,
        };
        let mut t = TouchCamera::default();
        t.step_with(at(1, 500.0, 500.0), &mut host);
        // Pull the ground left: the camera goes right (+x).
        t.step_with(at(1, 200.0, 500.0), &mut host);
        assert!(host.pos[0] > 2.9);
        // The preview shows the turn to the right (negative) before the lift.
        let turn = t.preview(&host).expect("a drag is followed");
        assert!((turn + core::f32::consts::FRAC_PI_2).abs() < 1e-3, "{turn}");
        let end = CameraInput {
            at: None,
            drag: 1,
            ended: Some((1, true)),
        };
        for _ in 0..60 {
            t.step_with(end, &mut host);
        }
        assert!(!t.busy());
        assert_eq!(t.preview(&host), None);
        // Facing +x is yaw -pi/2.
        assert!(
            (wrap_angle(host.yaw) + core::f32::consts::FRAC_PI_2).abs() < 1e-3,
            "{}",
            host.yaw
        );
    }

    #[test]
    fn short_or_backward_drags_only_pan() {
        let mut host = Flat {
            pos: [0.0, 0.0],
            yaw: 0.0,
        };
        let mut t = TouchCamera::default();
        t.step_with(at(1, 500.0, 500.0), &mut host);
        t.step_with(at(1, 500.0, 300.0), &mut host); // pull the ground up: the camera backs off
        let end = CameraInput {
            at: None,
            drag: 1,
            ended: Some((1, true)),
        };
        t.step_with(end, &mut host);
        assert!(t.orbit_left == 0.0 && host.yaw == 0.0);

        t.step_with(at(2, 500.0, 500.0), &mut host);
        t.step_with(at(2, 450.0, 500.0), &mut host);
        t.step_with(
            CameraInput {
                at: None,
                drag: 2,
                ended: Some((2, true)),
            },
            &mut host,
        );
        assert!(t.orbit_left == 0.0 && host.yaw == 0.0);
    }

    #[test]
    fn a_new_drag_stops_the_orbit() {
        let mut host = Flat {
            pos: [0.0, 0.0],
            yaw: 0.0,
        };
        let mut t = TouchCamera::default();
        t.step_with(at(1, 500.0, 500.0), &mut host);
        t.step_with(at(1, 100.0, 500.0), &mut host);
        t.step_with(
            CameraInput {
                at: None,
                drag: 1,
                ended: Some((1, true)),
            },
            &mut host,
        );
        assert!(t.busy());
        t.step_with(
            CameraInput {
                at: Some((500.0, 500.0)),
                drag: 2,
                ended: Some((1, true)),
            },
            &mut host,
        );
        let yaw = host.yaw;
        t.step_with(at(2, 500.0, 500.0), &mut host);
        assert_eq!(host.yaw, yaw);
    }

    fn end(drag: u32) -> CameraInput {
        CameraInput {
            at: None,
            drag,
            ended: Some((drag, true)),
        }
    }

    #[test]
    fn a_quick_drag_carries_on_and_slows() {
        let mut host = Flat {
            pos: [0.0, 0.0],
            yaw: 0.0,
        };
        let mut t = TouchCamera::default();
        t.step_with(at(1, 500.0, 500.0), &mut host);
        for i in 1..=4 {
            // A cell a tick, the camera going forward (-z).
            t.step_with(at(1, 500.0, 500.0 + 100.0 * i as f32), &mut host);
        }
        let lifted = host.pos[1];
        t.step_with(end(1), &mut host);
        let first = lifted - host.pos[1];
        assert!((first - 1.0).abs() < 1e-3, "{first}");
        for _ in 0..200 {
            t.step_with(end(1), &mut host);
        }
        let total = lifted - host.pos[1];
        assert!(total > 5.0 && total < 10.0, "{total}");
        assert_eq!(t.fling, [0.0; 2]);
    }

    #[test]
    fn a_pause_before_lifting_or_a_new_drag_stops_the_momentum() {
        let mut host = Flat {
            pos: [0.0, 0.0],
            yaw: 0.0,
        };
        let mut t = TouchCamera::default();
        t.step_with(at(1, 500.0, 500.0), &mut host);
        t.step_with(at(1, 500.0, 600.0), &mut host);
        t.step_with(at(1, 500.0, 700.0), &mut host);
        for _ in 0..FLING_SAMPLES {
            t.step_with(at(1, 500.0, 700.0), &mut host);
        }
        t.step_with(end(1), &mut host);
        assert_eq!(t.fling, [0.0; 2]);

        t.step_with(at(2, 500.0, 500.0), &mut host);
        t.step_with(at(2, 500.0, 700.0), &mut host);
        t.step_with(end(2), &mut host);
        assert_ne!(t.fling, [0.0; 2]);
        let pos = host.pos;
        t.step_with(
            CameraInput {
                at: Some((500.0, 500.0)),
                drag: 3,
                ended: Some((2, true)),
            },
            &mut host,
        );
        assert_eq!(t.fling, [0.0; 2]);
        t.step_with(at(3, 500.0, 500.0), &mut host);
        assert_eq!(host.pos, pos);
    }

    #[test]
    fn following_keeps_the_units_where_they_were_on_the_screen() {
        let mut host = Flat {
            pos: [0.0, 0.0],
            yaw: 0.0,
        };
        let mut f = Follow::new();
        let on = FollowRequest {
            on: true,
            started: 1,
        };
        let mut unit = [2.0f32, -3.0f32];
        let mut alive = true;
        let focus = |units: &mut Vec<u32>, unit: [f32; 2], alive: bool| {
            if !alive {
                units.clear();
            }
            (!units.is_empty()).then_some(unit)
        };
        assert!(f.step_with(on, &[7], &mut |u| focus(u, unit, alive), false, &mut host));
        // The unit walks; the camera goes after it and settles the same way from it.
        unit = [5.0, -8.0];
        for _ in 0..60 {
            assert!(f.step_with(on, &[], &mut |u| focus(u, unit, alive), false, &mut host));
        }
        assert!(
            (host.pos[0] - 3.0).abs() < 1e-2 && (host.pos[1] + 5.0).abs() < 1e-2,
            "{:?}",
            host.pos
        );
        // The player moves the camera: the unit is kept where it is now.
        host.pos = [5.0, -6.0];
        f.step_with(on, &[], &mut |u| focus(u, unit, alive), false, &mut host);
        unit = [6.0, -8.0];
        for _ in 0..60 {
            f.step_with(on, &[], &mut |u| focus(u, unit, alive), false, &mut host);
        }
        assert!(
            (host.pos[0] - 6.0).abs() < 1e-2 && (host.pos[1] + 6.0).abs() < 1e-2,
            "{:?}",
            host.pos
        );
        // While the fingers have the camera, following waits.
        host.pos = [0.0, 0.0];
        unit = [9.0, -9.0];
        f.step_with(on, &[], &mut |u| focus(u, unit, alive), true, &mut host);
        assert_eq!(host.pos, [0.0, 0.0]);
        alive = false;
        assert!(!f.step_with(on, &[], &mut |u| focus(u, unit, alive), false, &mut host));
        assert!(
            !f.step_with(on, &[], &mut |u| focus(u, unit, true), false, &mut host),
            "gone for good"
        );
    }

    #[test]
    fn the_stick_pans_the_way_it_is_pushed_faster_further() {
        let mut host = Flat {
            pos: [0.0, 0.0],
            yaw: 0.0,
        };
        let mut t = TouchCamera::default();
        // Up the screen is forward (-z when facing yaw 0).
        t.step_stick([0.0, -1.0], &mut host);
        assert!(
            (host.pos[1] + STICK_SPEED).abs() < 1e-5 && host.pos[0].abs() < 1e-5,
            "{:?}",
            host.pos
        );
        host.pos = [0.0, 0.0];
        t.step_stick([0.5, 0.0], &mut host);
        assert!(
            (host.pos[0] - STICK_SPEED * 0.25).abs() < 1e-5,
            "{:?}",
            host.pos
        );
        // Not while the fingers hold the ground.
        t.step_with(at(1, 500.0, 500.0), &mut host);
        let pos = host.pos;
        t.step_stick([1.0, 0.0], &mut host);
        assert_eq!(host.pos, pos);
    }

    #[test]
    fn camera_offsets_round_trip() {
        for yaw in [0.0f32, 0.7, -2.1, 3.0] {
            let o = to_camera([1.5, -0.5], yaw);
            let v = from_camera(o, yaw);
            assert!((v[0] - 1.5).abs() < 1e-5 && (v[1] + 0.5).abs() < 1e-5);
        }
        // Facing -z, a point ahead is +along.
        assert!((to_camera([0.0, -2.0], 0.0)[1] - 2.0).abs() < 1e-6);
    }

    #[test]
    fn polygon_tests() {
        let square = [(0, 0), (10, 0), (10, 10), (0, 10)];
        assert!(polygon_contains(&square, (5.0, 5.0)));
        assert!(!polygon_contains(&square, (15.0, 5.0)));
        let b = polygon_bounds(&square);
        assert_eq!((b.left, b.top, b.right, b.bottom), (0, 0, 10, 10));

        assert!(!polygon_contains(&[], (0.0, 0.0)));
        let empty = polygon_bounds(&[]);
        assert_eq!(
            (empty.left, empty.top, empty.right, empty.bottom),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn reset_clears_global_state() {
        let mut host = Flat {
            pos: [0.0, 0.0],
            yaw: 0.0,
        };
        camera_touch(0, 500.0, 500.0);
        step_camera(&mut host);
        camera_touch(0, 200.0, 500.0);
        step_camera(&mut host);
        set_lasso(&[0.0, 0.0, 10.0, 0.0, 10.0, 10.0]);
        set_gesture_drag(true);
        set_pan(0.5, -0.5);
        set_detach_choices(vec!["Ally".to_string()]);
        set_follow(true);
        step_follow(&mut host, &[7], &mut |u| {
            (!u.is_empty()).then_some([1.0, 2.0])
        });

        assert!(lasso().is_some());
        assert!(gesture_drag());
        assert_eq!(camera_preview()[0], 1.0);
        assert_eq!(detach_choices(), vec!["Ally".to_string()]);
        assert!(following());

        reset();

        assert_eq!(lasso(), None);
        assert!(!gesture_drag());
        assert_eq!(camera_preview(), [0.0, 0.0]);
        assert!(detach_choices().is_empty());
        assert!(!following());
        assert_eq!(*CAMERA.lock().unwrap(), CameraInput::default());
        assert_eq!(*PAN.lock().unwrap(), [0.0, 0.0]);
        assert!(!GAME.lock().unwrap().busy());
        assert_eq!(*FOLLOW_REQUEST.lock().unwrap(), FollowRequest::default());
        assert!(FOLLOW.lock().unwrap().units.is_empty());
    }
}
