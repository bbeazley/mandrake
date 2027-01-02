use core::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::camera::{ObserverController, ObserverLimits, myth_observer};

const CLUSTER_RADIUS: f32 = 12.0;
const CLUSTER_MERGE_RADIUS: f32 = 10.2;
const ENGAGEMENT_RADIUS: f32 = 12.0;
const KILL_DECAY_TICKS: u32 = 120;
const MIN_DWELL_TICKS: u32 = 120;
const SWITCH_HYSTERESIS: f32 = 1.35;
const INTERRUPT_THRESHOLD: f32 = 1.80;
const COMMENTATOR_CUE_DWELL_TICKS: u32 = 210;
const COMMENTATOR_SNAP_RADIUS: f32 = 8.0;
const LULL_TEAM_ROTATE_TICKS: u32 = 270;
const DRONE_ARC_DISTANCE: f32 = 30.0;

const PAN_SMOOTH_TIME: f32 = 0.65;
const GLIDE_SMOOTH_TIME: f32 = 0.55;
const PAN_MAX_SPEED: f32 = 120.0;
const ZOOM_SMOOTH_TIME: f32 = 0.85;
const ZOOM_MAX_SPEED: f32 = 4.0;
const YAW_SMOOTH_TIME: f32 = 0.90;
const YAW_MAX_SPEED: f32 = 1.2;

const ORBIT_RAD_PER_SEC: f32 = 5.0 * (PI / 180.0);
const BROADSIDE_SWAY_RAD: f32 = 10.0 * (PI / 180.0);
const BROADSIDE_SWAY_FREQ: f32 = 0.22;

const VELOCITY_LEAD_SECS: f32 = 0.45;
const MAX_VELOCITY_LEAD: f32 = 3.5;

const TIGHT_DUEL_ZOOM: f32 = 0.42;
const WIDE_CLASH_ZOOM: f32 = -1.65;
const CUE_DEFAULT_ZOOM: f32 = -0.45;
const LULL_DEFAULT_ZOOM: f32 = -0.55;
const DRONE_ARC_MAX_PULLOUT: f32 = 1.4;

const GLIDE_POS_EPS: f32 = 0.15;
const GLIDE_VEL_EPS: f32 = 0.25;
const GLIDE_ZOOM_EPS: f32 = 0.03;
const MANUAL_OVERRIDE_EPS: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectorUnit {
    pub x: f32,
    pub z: f32,
    pub vx: f32,
    pub vz: f32,
    pub team: i16,
    pub attacking: bool,
    pub damaged_recently: bool,
    pub health_frac: f32,
    pub value: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectorProjectile {
    pub x: f32,
    pub z: f32,
    pub explosive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectorKill {
    pub x: f32,
    pub z: f32,
    pub tick: u32,
    pub high_value: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectorObjective {
    pub x: f32,
    pub z: f32,
    pub contested: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DirectorSnapshot<'a> {
    pub tick: u32,
    pub units: &'a [DirectorUnit],
    pub projectiles: &'a [DirectorProjectile],
    pub recent_kills: &'a [DirectorKill],
    pub objectives: &'a [DirectorObjective],
}

#[derive(Clone, Copy, Debug)]
struct ActiveShot {
    focus: [f32; 2],
    started_tick: u32,
    is_combat: bool,
    lull_team: Option<i16>,
}

#[derive(Clone, Copy, Debug)]
struct CommentatorCue {
    target: [f32; 2],
    expires_tick: u32,
}

#[derive(Clone, Copy, Debug)]
struct ManualGlide {
    target: [f32; 2],
    base_zoom: f32,
    last_written_origin: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Debug)]
struct DroneArc {
    start_dist: f32,
    peak_pullout: f32,
}

#[derive(Clone, Debug)]
struct TeamCentroid {
    team: i16,
    sum_x: f32,
    sum_z: f32,
    count: u32,
}

#[derive(Clone, Debug)]
struct ClusterBuilder {
    unit_indices: Vec<usize>,
    sum_x: f32,
    sum_z: f32,
    weight_sum: f32,
    projectile_count: u32,
    explosive_count: u32,
    kill_count: u32,
    kill_score: f32,
    contested_objectives: u32,
    uncontested_objectives: u32,
    event_sum_x: f32,
    event_sum_z: f32,
    event_weight: f32,
}

impl ClusterBuilder {
    fn new() -> Self {
        Self {
            unit_indices: Vec::new(),
            sum_x: 0.0,
            sum_z: 0.0,
            weight_sum: 0.0,
            projectile_count: 0,
            explosive_count: 0,
            kill_count: 0,
            kill_score: 0.0,
            contested_objectives: 0,
            uncontested_objectives: 0,
            event_sum_x: 0.0,
            event_sum_z: 0.0,
            event_weight: 0.0,
        }
    }

    fn centroid(&self) -> [f32; 2] {
        let total = self.weight_sum + self.event_weight;
        if total > 1e-6 {
            [
                (self.sum_x + self.event_sum_x) / total,
                (self.sum_z + self.event_sum_z) / total,
            ]
        } else {
            [0.0, 0.0]
        }
    }

    fn add_unit(&mut self, idx: usize, unit: &DirectorUnit) {
        let w = 1.0
            + if unit.attacking { 1.5 } else { 0.0 }
            + if unit.damaged_recently { 1.0 } else { 0.0 };
        self.unit_indices.push(idx);
        self.sum_x += unit.x * w;
        self.sum_z += unit.z * w;
        self.weight_sum += w;
    }

    fn add_event(&mut self, x: f32, z: f32, weight: f32) {
        self.event_sum_x += x * weight;
        self.event_sum_z += z * weight;
        self.event_weight += weight;
    }

    fn merge_from(&mut self, other: Self) {
        self.unit_indices.extend(other.unit_indices);
        self.sum_x += other.sum_x;
        self.sum_z += other.sum_z;
        self.weight_sum += other.weight_sum;
        self.projectile_count += other.projectile_count;
        self.explosive_count += other.explosive_count;
        self.kill_count += other.kill_count;
        self.kill_score += other.kill_score;
        self.contested_objectives += other.contested_objectives;
        self.uncontested_objectives += other.uncontested_objectives;
        self.event_sum_x += other.event_sum_x;
        self.event_sum_z += other.event_sum_z;
        self.event_weight += other.event_weight;
    }
}

#[derive(Clone, Copy, Debug)]
struct Hotspot {
    center: [f32; 2],
    velocity: [f32; 2],
    radius: f32,
    score: f32,
    is_combat: bool,
    clash_axis: Option<[f32; 2]>,
}

#[derive(Clone, Debug)]
pub struct CinematicDirector {
    enabled: bool,
    focus: [f32; 2],
    focus_vel: [f32; 2],
    yaw: f32,
    yaw_vel: f32,
    zoom: f32,
    zoom_vel: f32,
    orbit_phase: f32,
    active_shot: Option<ActiveShot>,
    commentator_cue: Option<CommentatorCue>,
    manual_glide: Option<ManualGlide>,
    drone_arc: Option<DroneArc>,
    lull_team_index: usize,
    lull_switch_tick: u32,
}

impl Default for CinematicDirector {
    fn default() -> Self {
        Self::new()
    }
}

impl CinematicDirector {
    pub fn new() -> Self {
        Self {
            enabled: false,
            focus: [0.0, 0.0],
            focus_vel: [0.0, 0.0],
            yaw: 0.0,
            yaw_vel: 0.0,
            zoom: myth_observer::START_ZOOM,
            zoom_vel: 0.0,
            orbit_phase: 0.0,
            active_shot: None,
            commentator_cue: None,
            manual_glide: None,
            drone_arc: None,
            lull_team_index: 0,
            lull_switch_tick: 0,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn engage(&mut self, observer: &ObserverController) {
        self.sync_from_observer(observer);
        self.enabled = true;
        self.manual_glide = None;
        self.active_shot = None;
        self.commentator_cue = None;
        self.drone_arc = None;
    }

    pub fn disengage(&mut self) {
        self.enabled = false;
        self.commentator_cue = None;
        self.drone_arc = None;
    }

    pub fn toggle(&mut self, observer: &ObserverController) -> bool {
        if self.enabled {
            self.disengage();
        } else {
            self.engage(observer);
        }
        self.enabled
    }

    pub fn direct_to(
        &mut self,
        world_x: f32,
        world_z: f32,
        current_tick: u32,
        observer: &ObserverController,
    ) {
        if !world_x.is_finite() || !world_z.is_finite() {
            return;
        }
        if !self.enabled {
            self.sync_from_observer(observer);
            self.enabled = true;
            self.active_shot = None;
        }
        self.manual_glide = None;
        self.commentator_cue = Some(CommentatorCue {
            target: [world_x, world_z],
            expires_tick: current_tick.saturating_add(COMMENTATOR_CUE_DWELL_TICKS),
        });
        self.maybe_start_drone_arc([world_x, world_z]);
    }

    pub fn glide_to(&mut self, world_x: f32, world_z: f32, observer: &ObserverController) {
        if !world_x.is_finite() || !world_z.is_finite() {
            return;
        }
        if self.manual_glide.is_none() && !self.enabled {
            self.sync_from_observer(observer);
        }
        let target = [world_x, world_z];
        self.manual_glide = Some(ManualGlide {
            target,
            base_zoom: observer.zoom,
            last_written_origin: None,
        });
        self.maybe_start_drone_arc(target);
    }

    pub fn has_active_glide(&self) -> bool {
        self.manual_glide.is_some()
    }

    pub fn cancel_glide(&mut self) {
        self.manual_glide = None;
        if !self.enabled {
            self.drone_arc = None;
        }
    }

    pub fn step(
        &mut self,
        snapshot: &DirectorSnapshot<'_>,
        dt_secs: f32,
        observer: &mut ObserverController,
        limits: Option<&ObserverLimits>,
    ) -> bool {
        let dt = if dt_secs.is_finite() && dt_secs > 0.0 {
            dt_secs.min(0.25)
        } else {
            0.0
        };

        if !self.enabled {
            return self.step_manual_glide(dt, observer, limits);
        }

        if dt == 0.0 {
            self.apply_to_observer(observer, limits);
            return true;
        }

        let hotspots = build_hotspots(snapshot);
        let (target_focus, target_zoom, clash_axis) =
            self.select_framing(snapshot, &hotspots, observer.min_zoom);

        self.advance_springs(
            target_focus,
            target_zoom,
            clash_axis,
            PAN_SMOOTH_TIME,
            dt,
            observer.min_zoom,
            limits,
        );
        self.apply_to_observer(observer, limits);
        true
    }

    fn sync_from_observer(&mut self, observer: &ObserverController) {
        self.focus = focus_from_observer(observer);
        self.focus_vel = [0.0, 0.0];
        self.yaw = observer.yaw.rem_euclid(TAU);
        self.yaw_vel = 0.0;
        self.zoom = observer
            .zoom
            .clamp(observer.min_zoom, myth_observer::MAX_ZOOM);
        self.zoom_vel = 0.0;
        self.orbit_phase = 0.0;
    }

    fn maybe_start_drone_arc(&mut self, target: [f32; 2]) {
        let dist = hypot2(target[0] - self.focus[0], target[1] - self.focus[1]);
        if dist > DRONE_ARC_DISTANCE {
            let frac = ((dist - DRONE_ARC_DISTANCE) / 50.0).clamp(0.25, 1.0);
            self.drone_arc = Some(DroneArc {
                start_dist: dist,
                peak_pullout: frac * DRONE_ARC_MAX_PULLOUT,
            });
        }
    }

    fn step_manual_glide(
        &mut self,
        dt: f32,
        observer: &mut ObserverController,
        limits: Option<&ObserverLimits>,
    ) -> bool {
        let Some(mut glide) = self.manual_glide else {
            return false;
        };

        if let Some(prev_origin) = glide.last_written_origin {
            let moved = hypot2(
                observer.origin[0] - prev_origin[0],
                observer.origin[2] - prev_origin[1],
            );
            let manual_vel = observer.velocity.iter().any(|v| v.abs() > 1e-4);
            if moved > MANUAL_OVERRIDE_EPS || manual_vel {
                self.manual_glide = None;
                self.drone_arc = None;
                return false;
            }
        }

        if dt == 0.0 {
            self.apply_to_observer(observer, limits);
            glide.last_written_origin = Some([observer.origin[0], observer.origin[2]]);
            self.manual_glide = Some(glide);
            return true;
        }

        let target = clamp_focus_for_limits(glide.target, self.yaw, limits);
        let effective_zoom = self.apply_drone_arc_zoom(target, glide.base_zoom, observer.min_zoom);

        self.focus[0] = smooth_damp(
            self.focus[0],
            target[0],
            &mut self.focus_vel[0],
            GLIDE_SMOOTH_TIME,
            PAN_MAX_SPEED,
            dt,
        );
        self.focus[1] = smooth_damp(
            self.focus[1],
            target[1],
            &mut self.focus_vel[1],
            GLIDE_SMOOTH_TIME,
            PAN_MAX_SPEED,
            dt,
        );
        self.zoom = smooth_damp(
            self.zoom,
            effective_zoom,
            &mut self.zoom_vel,
            ZOOM_SMOOTH_TIME,
            ZOOM_MAX_SPEED,
            dt,
        )
        .clamp(observer.min_zoom, myth_observer::MAX_ZOOM);

        self.apply_to_observer(observer, limits);

        let remaining = hypot2(target[0] - self.focus[0], target[1] - self.focus[1]);
        let speed = hypot2(self.focus_vel[0], self.focus_vel[1]);
        let zoom_err = (self.zoom - glide.base_zoom).abs();
        if remaining < GLIDE_POS_EPS && speed < GLIDE_VEL_EPS && zoom_err < GLIDE_ZOOM_EPS {
            self.focus = target;
            self.focus_vel = [0.0, 0.0];
            self.zoom = glide
                .base_zoom
                .clamp(observer.min_zoom, myth_observer::MAX_ZOOM);
            self.zoom_vel = 0.0;
            self.apply_to_observer(observer, limits);
            self.manual_glide = None;
            self.drone_arc = None;
        } else {
            glide.last_written_origin = Some([observer.origin[0], observer.origin[2]]);
            self.manual_glide = Some(glide);
        }

        true
    }

    fn select_framing(
        &mut self,
        snapshot: &DirectorSnapshot<'_>,
        hotspots: &[Hotspot],
        min_zoom: f32,
    ) -> ([f32; 2], f32, Option<[f32; 2]>) {
        if let Some(cue) = self.commentator_cue {
            if snapshot.tick < cue.expires_tick {
                let nearby = hotspots
                    .iter()
                    .filter(|h| {
                        hypot2(h.center[0] - cue.target[0], h.center[1] - cue.target[1])
                            <= COMMENTATOR_SNAP_RADIUS
                    })
                    .max_by(|a, b| a.score.total_cmp(&b.score));
                if let Some(h) = nearby {
                    let target = lead_focus(h.center, h.velocity);
                    let zoom = desired_zoom_for_radius(h.radius, min_zoom);
                    return (target, zoom, h.clash_axis);
                }
                let zoom = CUE_DEFAULT_ZOOM.clamp(min_zoom, myth_observer::MAX_ZOOM);
                return (cue.target, zoom, None);
            }
            self.commentator_cue = None;
            self.active_shot = None;
        }

        let best_combat = hotspots
            .iter()
            .filter(|h| h.is_combat)
            .max_by(|a, b| a.score.total_cmp(&b.score));

        if let Some(best) = best_combat {
            let chosen = self.resolve_combat_shot(snapshot.tick, hotspots, *best);
            let target = lead_focus(chosen.center, chosen.velocity);
            let zoom = desired_zoom_for_radius(chosen.radius, min_zoom);
            return (target, zoom, chosen.clash_axis);
        }

        self.select_lull_framing(snapshot, min_zoom)
    }

    fn resolve_combat_shot(&mut self, tick: u32, hotspots: &[Hotspot], best: Hotspot) -> Hotspot {
        let Some(current) = self.active_shot else {
            self.maybe_start_drone_arc(best.center);
            self.active_shot = Some(ActiveShot {
                focus: best.center,
                started_tick: tick,
                is_combat: true,
                lull_team: None,
            });
            return best;
        };

        if !current.is_combat {
            self.maybe_start_drone_arc(best.center);
            self.active_shot = Some(ActiveShot {
                focus: best.center,
                started_tick: tick,
                is_combat: true,
                lull_team: None,
            });
            return best;
        }

        let current_hotspot = hotspots
            .iter()
            .filter(|h| {
                h.is_combat
                    && hypot2(
                        h.center[0] - current.focus[0],
                        h.center[1] - current.focus[1],
                    ) <= CLUSTER_RADIUS + 2.0
            })
            .max_by(|a, b| a.score.total_cmp(&b.score))
            .copied();

        let Some(cur) = current_hotspot else {
            self.maybe_start_drone_arc(best.center);
            self.active_shot = Some(ActiveShot {
                focus: best.center,
                started_tick: tick,
                is_combat: true,
                lull_team: None,
            });
            return best;
        };

        let same_cluster = hypot2(
            best.center[0] - cur.center[0],
            best.center[1] - cur.center[1],
        ) <= CLUSTER_RADIUS;
        if same_cluster {
            self.active_shot = Some(ActiveShot {
                focus: cur.center,
                ..current
            });
            return cur;
        }

        let elapsed = tick.saturating_sub(current.started_tick);
        let interrupt = best.score >= cur.score * INTERRUPT_THRESHOLD;
        let hysteresis_switch =
            elapsed >= MIN_DWELL_TICKS && best.score >= cur.score * SWITCH_HYSTERESIS;

        if interrupt || hysteresis_switch {
            self.maybe_start_drone_arc(best.center);
            self.active_shot = Some(ActiveShot {
                focus: best.center,
                started_tick: tick,
                is_combat: true,
                lull_team: None,
            });
            best
        } else {
            self.active_shot = Some(ActiveShot {
                focus: cur.center,
                ..current
            });
            cur
        }
    }

    fn select_lull_framing(
        &mut self,
        snapshot: &DirectorSnapshot<'_>,
        min_zoom: f32,
    ) -> ([f32; 2], f32, Option<[f32; 2]>) {
        let mut teams: Vec<i16> = Vec::new();
        for u in snapshot.units {
            if u.x.is_finite() && u.z.is_finite() && !teams.contains(&u.team) {
                teams.push(u.team);
            }
        }
        teams.sort_unstable();

        if teams.is_empty() {
            if let Some(obj) = snapshot
                .objectives
                .iter()
                .find(|o| o.x.is_finite() && o.z.is_finite())
            {
                let zoom = LULL_DEFAULT_ZOOM.clamp(min_zoom, myth_observer::MAX_ZOOM);
                return ([obj.x, obj.z], zoom, None);
            }
            return (self.focus, self.zoom, None);
        }

        let current_lull_team = self
            .active_shot
            .as_ref()
            .filter(|s| !s.is_combat)
            .and_then(|s| s.lull_team);

        let should_rotate = match current_lull_team {
            None => true,
            Some(t) if !teams.contains(&t) => true,
            Some(_) => {
                teams.len() > 1
                    && snapshot.tick.saturating_sub(self.lull_switch_tick) >= LULL_TEAM_ROTATE_TICKS
            }
        };

        let team = if should_rotate {
            if let Some(prev_team) = current_lull_team {
                if let Some(pos) = teams.iter().position(|&t| t == prev_team) {
                    self.lull_team_index = (pos + 1) % teams.len();
                } else {
                    self.lull_team_index %= teams.len();
                }
            } else {
                self.lull_team_index %= teams.len();
            }
            self.lull_switch_tick = snapshot.tick;
            teams[self.lull_team_index]
        } else {
            current_lull_team.unwrap_or(teams[0])
        };

        let (center, vel, radius) = team_vanguard_framing(snapshot.units, team);
        let changed_team = current_lull_team != Some(team);
        if changed_team {
            self.maybe_start_drone_arc(center);
        }
        self.active_shot = Some(ActiveShot {
            focus: center,
            started_tick: self.lull_switch_tick,
            is_combat: false,
            lull_team: Some(team),
        });

        let target = lead_focus(center, vel);
        let zoom = desired_zoom_for_radius(radius, min_zoom).min(LULL_DEFAULT_ZOOM.max(min_zoom));
        (target, zoom, None)
    }

    fn apply_drone_arc_zoom(&mut self, target: [f32; 2], base_zoom: f32, min_zoom: f32) -> f32 {
        let Some(arc) = self.drone_arc else {
            return base_zoom.clamp(min_zoom, myth_observer::MAX_ZOOM);
        };
        let remaining = hypot2(target[0] - self.focus[0], target[1] - self.focus[1]);
        let progress = (1.0 - remaining / arc.start_dist.max(1.0)).clamp(0.0, 1.0);
        if remaining < 4.0 || progress > 0.95 {
            self.drone_arc = None;
            return base_zoom.clamp(min_zoom, myth_observer::MAX_ZOOM);
        }
        let bell = (progress * PI).sin().max(0.0).powf(1.2);
        (base_zoom - arc.peak_pullout * bell).clamp(min_zoom, myth_observer::MAX_ZOOM)
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_springs(
        &mut self,
        raw_target: [f32; 2],
        base_zoom: f32,
        clash_axis: Option<[f32; 2]>,
        pan_smooth_time: f32,
        dt: f32,
        min_zoom: f32,
        limits: Option<&ObserverLimits>,
    ) {
        self.orbit_phase = (self.orbit_phase + dt * BROADSIDE_SWAY_FREQ).rem_euclid(TAU);

        let desired_yaw = match clash_axis {
            Some([ax, az]) => {
                // Broadside views are perpendicular to the opposing armies' separation vector.
                let yaw_a = (-az).atan2(ax).rem_euclid(TAU);
                let yaw_b = (yaw_a + PI).rem_euclid(TAU);
                let diff_a = shortest_angle_diff(self.yaw, yaw_a).abs();
                let diff_b = shortest_angle_diff(self.yaw, yaw_b).abs();
                let base_broadside = if diff_a <= diff_b { yaw_a } else { yaw_b };
                (base_broadside + self.orbit_phase.sin() * BROADSIDE_SWAY_RAD).rem_euclid(TAU)
            }
            None => (self.yaw + ORBIT_RAD_PER_SEC * dt).rem_euclid(TAU),
        };

        let yaw_diff = shortest_angle_diff(self.yaw, desired_yaw);
        let unwrapped_yaw = smooth_damp(
            0.0,
            yaw_diff,
            &mut self.yaw_vel,
            YAW_SMOOTH_TIME,
            YAW_MAX_SPEED,
            dt,
        );
        self.yaw = (self.yaw + unwrapped_yaw).rem_euclid(TAU);

        let target = clamp_focus_for_limits(raw_target, self.yaw, limits);
        let effective_zoom = self.apply_drone_arc_zoom(target, base_zoom, min_zoom);

        self.focus[0] = smooth_damp(
            self.focus[0],
            target[0],
            &mut self.focus_vel[0],
            pan_smooth_time,
            PAN_MAX_SPEED,
            dt,
        );
        self.focus[1] = smooth_damp(
            self.focus[1],
            target[1],
            &mut self.focus_vel[1],
            pan_smooth_time,
            PAN_MAX_SPEED,
            dt,
        );
        self.zoom = smooth_damp(
            self.zoom,
            effective_zoom,
            &mut self.zoom_vel,
            ZOOM_SMOOTH_TIME,
            ZOOM_MAX_SPEED,
            dt,
        )
        .clamp(min_zoom, myth_observer::MAX_ZOOM);
    }

    fn apply_to_observer(
        &mut self,
        observer: &mut ObserverController,
        limits: Option<&ObserverLimits>,
    ) {
        let mut origin = origin_from_focus(self.focus, self.yaw);
        if let Some(limits) = limits {
            let clamped = clamp_origin_to_limits(origin, self.yaw, limits);
            if (clamped[0] - origin[0]).abs() > 1e-5 || (clamped[1] - origin[1]).abs() > 1e-5 {
                origin = clamped;
                let f = observer_forward(self.yaw);
                let r = myth_observer::ORBIT_PIVOT_DISTANCE;
                self.focus = [origin[0] + r * f[0], origin[1] + r * f[1]];
                self.focus_vel = [0.0, 0.0];
            }
        }
        observer.origin[0] = origin[0];
        observer.origin[2] = origin[1];
        observer.yaw = self.yaw;
        observer.set_zoom(self.zoom);
        observer.stop();
    }
}

fn build_hotspots(snapshot: &DirectorSnapshot<'_>) -> Vec<Hotspot> {
    let mut builders: Vec<ClusterBuilder> = Vec::new();

    for (idx, u) in snapshot.units.iter().enumerate() {
        if !u.x.is_finite() || !u.z.is_finite() {
            continue;
        }
        let nearest = builders
            .iter()
            .enumerate()
            .filter_map(|(bi, b)| {
                let c = b.centroid();
                let d = hypot2(u.x - c[0], u.z - c[1]);
                (d <= CLUSTER_RADIUS).then_some((bi, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((bi, _)) = nearest {
            builders[bi].add_unit(idx, u);
        } else {
            let mut b = ClusterBuilder::new();
            b.add_unit(idx, u);
            builders.push(b);
        }
    }

    let mut i = 0;
    while i < builders.len() {
        let mut j = i + 1;
        while j < builders.len() {
            let ci = builders[i].centroid();
            let cj = builders[j].centroid();
            if hypot2(ci[0] - cj[0], ci[1] - cj[1]) <= CLUSTER_MERGE_RADIUS {
                let other = builders.remove(j);
                builders[i].merge_from(other);
            } else {
                j += 1;
            }
        }
        i += 1;
    }

    let attach_or_create = |builders: &mut Vec<ClusterBuilder>, x: f32, z: f32| -> usize {
        let nearest = builders
            .iter()
            .enumerate()
            .filter_map(|(bi, b)| {
                let c = b.centroid();
                let d = hypot2(x - c[0], z - c[1]);
                (d <= CLUSTER_RADIUS).then_some((bi, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((bi, _)) = nearest {
            bi
        } else {
            builders.push(ClusterBuilder::new());
            builders.len() - 1
        }
    };

    for p in snapshot.projectiles {
        if !p.x.is_finite() || !p.z.is_finite() {
            continue;
        }
        let bi = attach_or_create(&mut builders, p.x, p.z);
        builders[bi].projectile_count += 1;
        if p.explosive {
            builders[bi].explosive_count += 1;
            builders[bi].add_event(p.x, p.z, 2.0);
        } else {
            builders[bi].add_event(p.x, p.z, 0.5);
        }
    }

    for k in snapshot.recent_kills {
        if !k.x.is_finite() || !k.z.is_finite() {
            continue;
        }
        let age = snapshot.tick.saturating_sub(k.tick);
        if age >= KILL_DECAY_TICKS {
            continue;
        }
        let decay = 1.0 - (age as f32 / KILL_DECAY_TICKS as f32);
        let weight = decay * if k.high_value { 2.5 } else { 1.0 };
        let bi = attach_or_create(&mut builders, k.x, k.z);
        builders[bi].kill_count += 1;
        builders[bi].kill_score += weight;
        builders[bi].add_event(k.x, k.z, 1.5 * decay);
    }

    for obj in snapshot.objectives {
        if !obj.x.is_finite() || !obj.z.is_finite() {
            continue;
        }
        let bi = attach_or_create(&mut builders, obj.x, obj.z);
        if obj.contested {
            builders[bi].contested_objectives += 1;
            builders[bi].add_event(obj.x, obj.z, 2.0);
        } else {
            builders[bi].uncontested_objectives += 1;
            builders[bi].add_event(obj.x, obj.z, 0.5);
        }
    }

    builders
        .into_iter()
        .map(|b| score_cluster(b, snapshot.units))
        .collect()
}

fn score_cluster(b: ClusterBuilder, units: &[DirectorUnit]) -> Hotspot {
    let center = b.centroid();
    let mut team_centroids: Vec<TeamCentroid> = Vec::new();
    let mut attacking_count = 0u32;
    let mut damaged_count = 0u32;
    let mut total_value = 0.0f32;
    let mut low_hp_pressure = 0.0f32;
    let mut vel_sum = [0.0f32; 2];
    let mut dist_sq_sum = 0.0f32;
    let mut max_dist = 0.0f32;

    for &idx in &b.unit_indices {
        let u = &units[idx];
        if u.attacking {
            attacking_count += 1;
        }
        if u.damaged_recently {
            damaged_count += 1;
        }
        total_value += u.value.clamp(0.0, 20.0);
        low_hp_pressure += 1.0 - u.health_frac.clamp(0.0, 1.0);
        if u.vx.is_finite() && u.vz.is_finite() {
            vel_sum[0] += u.vx;
            vel_sum[1] += u.vz;
        }
        let d = hypot2(u.x - center[0], u.z - center[1]);
        dist_sq_sum += d * d;
        if d > max_dist {
            max_dist = d;
        }

        if let Some(tc) = team_centroids.iter_mut().find(|t| t.team == u.team) {
            tc.sum_x += u.x;
            tc.sum_z += u.z;
            tc.count += 1;
        } else {
            team_centroids.push(TeamCentroid {
                team: u.team,
                sum_x: u.x,
                sum_z: u.z,
                count: 1,
            });
        }
    }

    let unit_count = b.unit_indices.len();
    let velocity = if unit_count > 0 {
        [
            vel_sum[0] / unit_count as f32,
            vel_sum[1] / unit_count as f32,
        ]
    } else {
        [0.0, 0.0]
    };

    let radius = if unit_count > 1 {
        let rms = (dist_sq_sum / unit_count as f32).sqrt();
        (rms * 0.6 + max_dist * 0.4).clamp(1.0, 30.0)
    } else {
        2.0
    };

    let mut opposing_engaged = false;
    if team_centroids.len() >= 2 {
        'outer: for (ai, &idx_a) in b.unit_indices.iter().enumerate() {
            let ua = &units[idx_a];
            for &idx_b in &b.unit_indices[ai + 1..] {
                let ub = &units[idx_b];
                if ua.team != ub.team && hypot2(ua.x - ub.x, ua.z - ub.z) <= ENGAGEMENT_RADIUS {
                    opposing_engaged = true;
                    break 'outer;
                }
            }
        }
    }

    let clash_axis = if team_centroids.len() >= 2 {
        team_centroids.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.team.cmp(&b.team)));
        let ca = [
            team_centroids[0].sum_x / team_centroids[0].count as f32,
            team_centroids[0].sum_z / team_centroids[0].count as f32,
        ];
        let cb = [
            team_centroids[1].sum_x / team_centroids[1].count as f32,
            team_centroids[1].sum_z / team_centroids[1].count as f32,
        ];
        let dx = cb[0] - ca[0];
        let dz = cb[1] - ca[1];
        let len = hypot2(dx, dz);
        (len > 0.5).then_some([dx / len, dz / len])
    } else {
        None
    };

    let is_combat = opposing_engaged
        || attacking_count > 0
        || damaged_count > 0
        || b.projectile_count > 0
        || b.kill_count > 0
        || b.contested_objectives > 0;

    let multikill_mult = if b.kill_count >= 2 {
        1.0 + 0.35 * (b.kill_count - 1).min(5) as f32
    } else {
        1.0
    };

    let score = if is_combat {
        (if opposing_engaged { 12.0 } else { 0.0 })
            + attacking_count as f32 * 4.5
            + damaged_count as f32 * 3.5
            + b.projectile_count as f32 * 2.5
            + b.explosive_count as f32 * 9.0
            + b.kill_score * 10.0 * multikill_mult
            + b.contested_objectives as f32 * 14.0
            + total_value.min(20.0) * 0.4
            + low_hp_pressure.min(10.0) * 0.5
    } else {
        0.5 + (unit_count.min(10) as f32) * 0.1 + b.uncontested_objectives as f32 * 1.5
    };

    Hotspot {
        center,
        velocity,
        radius,
        score,
        is_combat,
        clash_axis,
    }
}

fn team_vanguard_framing(units: &[DirectorUnit], team: i16) -> ([f32; 2], [f32; 2], f32) {
    let mut team_units: Vec<&DirectorUnit> = Vec::new();
    let mut sum_vx = 0.0f32;
    let mut sum_vz = 0.0f32;
    let mut sum_x = 0.0f32;
    let mut sum_z = 0.0f32;

    for u in units {
        if u.team == team && u.x.is_finite() && u.z.is_finite() {
            team_units.push(u);
            sum_x += u.x;
            sum_z += u.z;
            if u.vx.is_finite() && u.vz.is_finite() {
                sum_vx += u.vx;
                sum_vz += u.vz;
            }
        }
    }

    let count = team_units.len();
    if count == 0 {
        return ([0.0, 0.0], [0.0, 0.0], 6.0);
    }

    let mean_x = sum_x / count as f32;
    let mean_z = sum_z / count as f32;
    let mean_vx = sum_vx / count as f32;
    let mean_vz = sum_vz / count as f32;
    let speed = hypot2(mean_vx, mean_vz);

    let center = if speed > 0.05 {
        let dir = [mean_vx / speed, mean_vz / speed];
        let mut wx = 0.0f32;
        let mut wz = 0.0f32;
        let mut wsum = 0.0f32;
        for u in &team_units {
            let proj = (u.x - mean_x) * dir[0] + (u.z - mean_z) * dir[1];
            let w = if proj > 0.0 {
                1.0 + (proj / 10.0).min(1.5)
            } else {
                0.6
            };
            wx += u.x * w;
            wz += u.z * w;
            wsum += w;
        }
        [wx / wsum, wz / wsum]
    } else {
        [mean_x, mean_z]
    };

    let mut dist_sq_sum = 0.0f32;
    for u in &team_units {
        let d = hypot2(u.x - center[0], u.z - center[1]);
        dist_sq_sum += d * d;
    }
    let radius = (dist_sq_sum / count as f32).sqrt().clamp(3.0, 22.0);
    (center, [mean_vx, mean_vz], radius)
}

fn desired_zoom_for_radius(radius: f32, min_zoom: f32) -> f32 {
    let t = ((radius - 3.0) / 19.0).clamp(0.0, 1.0);
    let raw = TIGHT_DUEL_ZOOM + t * (WIDE_CLASH_ZOOM - TIGHT_DUEL_ZOOM);
    raw.clamp(min_zoom, myth_observer::MAX_ZOOM)
}

fn lead_focus(center: [f32; 2], vel: [f32; 2]) -> [f32; 2] {
    let mut lx = vel[0] * VELOCITY_LEAD_SECS;
    let mut lz = vel[1] * VELOCITY_LEAD_SECS;
    let mag = hypot2(lx, lz);
    if mag > MAX_VELOCITY_LEAD {
        let s = MAX_VELOCITY_LEAD / mag;
        lx *= s;
        lz *= s;
    }
    [center[0] + lx, center[1] + lz]
}

fn observer_forward(yaw: f32) -> [f32; 2] {
    [-yaw.sin(), -yaw.cos()]
}

fn focus_from_observer(observer: &ObserverController) -> [f32; 2] {
    let f = observer_forward(observer.yaw);
    let r = myth_observer::ORBIT_PIVOT_DISTANCE;
    [observer.origin[0] + r * f[0], observer.origin[2] + r * f[1]]
}

fn origin_from_focus(focus: [f32; 2], yaw: f32) -> [f32; 2] {
    let f = observer_forward(yaw);
    let r = myth_observer::ORBIT_PIVOT_DISTANCE;
    [focus[0] - r * f[0], focus[1] - r * f[1]]
}

fn clamp_origin_to_limits(origin: [f32; 2], yaw: f32, limits: &ObserverLimits) -> [f32; 2] {
    let facing = (yaw - FRAC_PI_2).rem_euclid(TAU);
    let [low_y, low_x, high_y, high_x] = limits.edges(facing);
    let min_x = limits.half_width - high_x;
    let max_x = limits.half_width - low_x;
    let min_z = low_y - limits.half_height;
    let max_z = high_y - limits.half_height;
    let (lo_x, hi_x) = if min_x <= max_x {
        (min_x, max_x)
    } else {
        (max_x, min_x)
    };
    let (lo_z, hi_z) = if min_z <= max_z {
        (min_z, max_z)
    } else {
        (max_z, min_z)
    };
    [origin[0].clamp(lo_x, hi_x), origin[1].clamp(lo_z, hi_z)]
}

fn clamp_focus_for_limits(focus: [f32; 2], yaw: f32, limits: Option<&ObserverLimits>) -> [f32; 2] {
    let Some(limits) = limits else {
        return focus;
    };
    let origin = clamp_origin_to_limits(origin_from_focus(focus, yaw), yaw, limits);
    let f = observer_forward(yaw);
    let r = myth_observer::ORBIT_PIVOT_DISTANCE;
    [origin[0] + r * f[0], origin[1] + r * f[1]]
}

fn shortest_angle_diff(from: f32, to: f32) -> f32 {
    let mut diff = (to - from).rem_euclid(TAU);
    if diff > PI {
        diff -= TAU;
    }
    diff
}

fn hypot2(x: f32, z: f32) -> f32 {
    x.hypot(z)
}

fn smooth_damp(
    current: f32,
    target: f32,
    velocity: &mut f32,
    smooth_time: f32,
    max_speed: f32,
    dt: f32,
) -> f32 {
    let smooth_time = smooth_time.max(1e-4);
    let omega = 2.0 / smooth_time;
    let x = omega * dt;
    let exp = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x);
    let mut change = current - target;
    let max_change = max_speed * smooth_time;
    change = change.clamp(-max_change, max_change);
    let adjusted_target = current - change;
    let temp = (*velocity + omega * change) * dt;
    *velocity = (*velocity - omega * temp) * exp;
    let mut output = adjusted_target + (change + temp) * exp;
    if (target - current > 0.0) == (output > target) {
        output = target;
        *velocity = 0.0;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera;

    fn make_observer(origin_x: f32, origin_z: f32, yaw: f32, zoom: f32) -> ObserverController {
        let mut obs = ObserverController::from_camera(&Camera::default());
        obs.origin = [origin_x, myth_observer::START_HEIGHT, origin_z];
        obs.yaw = yaw.rem_euclid(TAU);
        obs.set_zoom(zoom);
        obs
    }

    fn unit(x: f32, z: f32, team: i16, attacking: bool) -> DirectorUnit {
        DirectorUnit {
            x,
            z,
            vx: 0.0,
            vz: 0.0,
            team,
            attacking,
            damaged_recently: false,
            health_frac: 1.0,
            value: 1.0,
        }
    }

    fn step_ticks(
        director: &mut CinematicDirector,
        obs: &mut ObserverController,
        limits: Option<&ObserverLimits>,
        start_tick: u32,
        ticks: u32,
        mut build_snapshot: impl FnMut(
            u32,
        ) -> (
            Vec<DirectorUnit>,
            Vec<DirectorProjectile>,
            Vec<DirectorKill>,
            Vec<DirectorObjective>,
        ),
    ) {
        let dt = 1.0 / 30.0;
        for i in 0..ticks {
            let tick = start_tick + i;
            let (units, projs, kills, objs) = build_snapshot(tick);
            let snap = DirectorSnapshot {
                tick,
                units: &units,
                projectiles: &projs,
                recent_kills: &kills,
                objectives: &objs,
            };
            director.step(&snap, dt, obs, limits);
        }
    }

    #[test]
    fn engage_has_zero_jump_and_preserves_state() {
        let mut obs = make_observer(14.5, -22.25, 1.23, -0.75);
        let before_origin = obs.origin;
        let before_yaw = obs.yaw;
        let before_zoom = obs.zoom;

        let mut dir = CinematicDirector::new();
        assert!(!dir.is_enabled());
        dir.engage(&obs);
        assert!(dir.is_enabled());

        let snap = DirectorSnapshot::default();
        assert!(dir.step(&snap, 0.0, &mut obs, None));
        assert!((obs.origin[0] - before_origin[0]).abs() < 1e-4);
        assert!((obs.origin[2] - before_origin[2]).abs() < 1e-4);
        assert!((obs.yaw - before_yaw).abs() < 1e-5);
        assert!((obs.zoom - before_zoom).abs() < 1e-5);

        assert!(!dir.toggle(&obs));
        assert!(!dir.is_enabled());
        assert!(!dir.step(&snap, 1.0 / 30.0, &mut obs, None));
    }

    #[test]
    fn combat_beats_idle_and_explosive_kill_spike_interrupts() {
        let mut obs = make_observer(0.0, 0.0, 0.0, 0.0);
        let mut dir = CinematicDirector::new();
        dir.engage(&obs);

        // Idle cluster at (-40, 0), small combat skirmish at (20, 0).
        step_ticks(&mut dir, &mut obs, None, 0, 120, |_| {
            let units = vec![
                unit(-40.0, 0.0, 0, false),
                unit(-39.0, 1.0, 0, false),
                unit(-41.0, -1.0, 0, false),
                unit(20.0, 0.0, 0, true),
                unit(22.0, 0.0, 1, true),
            ];
            (units, vec![], vec![], vec![])
        });

        let focus_after_skirmish = focus_from_observer(&obs);
        assert!(
            hypot2(focus_after_skirmish[0] - 21.0, focus_after_skirmish[1]) < 4.0,
            "expected camera on combat cluster near (21, 0), got {:?}",
            focus_after_skirmish
        );

        // Only 20 ticks into dwell (well under MIN_DWELL_TICKS=120), an explosive + multi-kill spike
        // erupts at (-35, 30) and must interrupt immediately.
        step_ticks(&mut dir, &mut obs, None, 120, 90, |t| {
            let units = vec![
                unit(20.0, 0.0, 0, true),
                unit(22.0, 0.0, 1, true),
                unit(-35.0, 30.0, 0, true),
                unit(-33.0, 30.0, 1, true),
            ];
            let projs = vec![DirectorProjectile {
                x: -34.0,
                z: 30.0,
                explosive: true,
            }];
            let kills = vec![
                DirectorKill {
                    x: -34.0,
                    z: 30.0,
                    tick: 120.min(t),
                    high_value: true,
                },
                DirectorKill {
                    x: -35.0,
                    z: 31.0,
                    tick: 120.min(t),
                    high_value: false,
                },
            ];
            (units, projs, kills, vec![])
        });

        let focus_after_spike = focus_from_observer(&obs);
        assert!(
            hypot2(focus_after_spike[0] - (-34.0), focus_after_spike[1] - 30.0) < 6.0,
            "expected high-priority interrupt to move camera to (-34, 30), got {:?}",
            focus_after_spike
        );
    }

    #[test]
    fn hysteresis_and_dwell_prevent_ping_pong_between_equal_fights() {
        let mut obs = make_observer(0.0, 0.0, 0.0, 0.0);
        let mut dir = CinematicDirector::new();
        dir.engage(&obs);

        // Two equal fights at (-30, 0) and (30, 0) with tiny alternating noise (one extra projectile).
        let mut locked_side: Option<f32> = None;
        let mut switches = 0u32;

        for t in 0..360 {
            let mut units = vec![
                unit(-30.0, 0.0, 0, true),
                unit(-28.0, 0.0, 1, true),
                unit(30.0, 0.0, 0, true),
                unit(32.0, 0.0, 1, true),
            ];
            // Slight alternating damage so scores wobble within hysteresis (<1.35x).
            if (t / 30) % 2 == 0 {
                units[0].damaged_recently = true;
            } else {
                units[2].damaged_recently = true;
            }
            let snap = DirectorSnapshot {
                tick: t,
                units: &units,
                projectiles: &[],
                recent_kills: &[],
                objectives: &[],
            };
            dir.step(&snap, 1.0 / 30.0, &mut obs, None);

            if t >= 90 {
                let focus = focus_from_observer(&obs);
                let side = focus[0].signum();
                if let Some(prev) = locked_side {
                    if prev != side {
                        switches += 1;
                        locked_side = Some(side);
                    }
                } else {
                    locked_side = Some(side);
                }
            }
        }

        assert_eq!(
            switches, 0,
            "hysteresis should prevent ping-ponging between equal fights"
        );
    }

    #[test]
    fn lull_choreography_cycles_between_teams() {
        let mut obs = make_observer(0.0, 0.0, 0.0, 0.0);
        let mut dir = CinematicDirector::new();
        dir.engage(&obs);

        let units = vec![
            DirectorUnit {
                vx: 1.0,
                ..unit(-40.0, -20.0, 0, false)
            },
            DirectorUnit {
                vx: -1.0,
                ..unit(40.0, 20.0, 1, false)
            },
        ];

        step_ticks(&mut dir, &mut obs, None, 0, 120, |_| {
            (units.clone(), vec![], vec![], vec![])
        });
        let focus_first = focus_from_observer(&obs);
        assert!(
            focus_first[0] < -20.0,
            "expected lull to start on team 0 near -40, got {:?}",
            focus_first
        );

        // Advance past LULL_TEAM_ROTATE_TICKS (270) and give spring time to settle on team 1.
        step_ticks(&mut dir, &mut obs, None, 120, 270, |_| {
            (units.clone(), vec![], vec![], vec![])
        });
        let focus_second = focus_from_observer(&obs);
        assert!(
            focus_second[0] > 20.0,
            "expected lull to cycle to team 1 near +40, got {:?}",
            focus_second
        );
    }

    #[test]
    fn dynamic_zoom_frames_tight_duels_closer_than_wide_clashes() {
        let mut obs_duel = make_observer(0.0, 0.0, 0.0, 0.0);
        let mut dir_duel = CinematicDirector::new();
        dir_duel.engage(&obs_duel);

        step_ticks(&mut dir_duel, &mut obs_duel, None, 0, 150, |_| {
            (
                vec![unit(0.0, 0.0, 0, true), unit(2.0, 0.0, 1, true)],
                vec![],
                vec![],
                vec![],
            )
        });

        let mut obs_clash = make_observer(0.0, 0.0, 0.0, 0.0);
        let mut dir_clash = CinematicDirector::new();
        dir_clash.engage(&obs_clash);

        // Wide multi-unit clash spanning ~20 cells.
        let mut wide_units = Vec::new();
        for i in 0..8 {
            let angle = (i as f32 / 8.0) * TAU;
            wide_units.push(unit(angle.cos() * 11.0, angle.sin() * 11.0, 0, true));
            wide_units.push(unit(angle.cos() * 9.0, angle.sin() * 9.0, 1, true));
        }
        wide_units.push(unit(0.0, 0.0, 0, true));
        wide_units.push(unit(1.0, 0.0, 1, true));

        step_ticks(&mut dir_clash, &mut obs_clash, None, 0, 150, |_| {
            (wide_units.clone(), vec![], vec![], vec![])
        });

        // Higher zoom value in ObserverController means closer to the ground.
        assert!(
            obs_duel.zoom > obs_clash.zoom + 0.3,
            "tight duel zoom ({}) should be closer (more positive) than wide clash zoom ({})",
            obs_duel.zoom,
            obs_clash.zoom
        );
    }

    #[test]
    fn commentator_direct_to_overrides_holds_and_resumes_auto_scan() {
        let mut obs = make_observer(0.0, 0.0, 0.0, 0.0);
        let mut dir = CinematicDirector::new();
        dir.engage(&obs);

        // Main fight at (50, 0).
        let fight = vec![unit(50.0, 0.0, 0, true), unit(52.0, 0.0, 1, true)];
        step_ticks(&mut dir, &mut obs, None, 0, 120, |_| {
            (fight.clone(), vec![], vec![], vec![])
        });
        assert!(focus_from_observer(&obs)[0] > 40.0);

        // Commentator clicks empty terrain at (-25, -15) at tick 120.
        dir.direct_to(-25.0, -15.0, 120, &obs);
        step_ticks(&mut dir, &mut obs, None, 120, 150, |_| {
            (fight.clone(), vec![], vec![], vec![])
        });
        let during_cue = focus_from_observer(&obs);
        assert!(
            hypot2(during_cue[0] - (-25.0), during_cue[1] - (-15.0)) < 3.0,
            "expected commentator cue to hold (-25, -15), got {:?}",
            during_cue
        );

        // After cue expires (120 + 210 = 330), director should resume framing the fight at (50, 0).
        step_ticks(&mut dir, &mut obs, None, 270, 210, |_| {
            (fight.clone(), vec![], vec![], vec![])
        });
        let after_cue = focus_from_observer(&obs);
        assert!(
            hypot2(after_cue[0] - 51.0, after_cue[1]) < 5.0,
            "expected auto-scan to resume fight at (51, 0), got {:?}",
            after_cue
        );
    }

    #[test]
    fn commentator_direct_to_frames_nearby_cluster() {
        let mut obs = make_observer(0.0, 0.0, 0.0, 0.0);
        let mut dir = CinematicDirector::new();
        dir.engage(&obs);

        // Active cluster at (-20, 10), commentator clicks 5 cells away at (-25, 10).
        let units = vec![
            unit(-20.0, 10.0, 0, true),
            unit(-19.0, 10.0, 1, true),
            unit(60.0, 0.0, 0, true),
            unit(62.0, 0.0, 1, true),
        ];
        dir.direct_to(-25.0, 10.0, 0, &obs);
        step_ticks(&mut dir, &mut obs, None, 0, 120, |_| {
            (units.clone(), vec![], vec![], vec![])
        });
        let focus = focus_from_observer(&obs);
        assert!(
            hypot2(focus[0] - (-19.5), focus[1] - 10.0) < 2.5,
            "expected cue within 8 cells to gently frame nearby cluster at (-19.5, 10), got {:?}",
            focus
        );
    }

    #[test]
    fn manual_glide_converges_and_clears_when_auto_cam_off() {
        let mut obs = make_observer(0.0, 0.0, 0.0, -0.5);
        let mut dir = CinematicDirector::new();
        assert!(!dir.is_enabled());

        dir.glide_to(45.0, -30.0, &obs);
        assert!(dir.has_active_glide());

        let snap = DirectorSnapshot::default();
        let mut drove_any = false;
        for _ in 0..300 {
            if dir.step(&snap, 1.0 / 30.0, &mut obs, None) {
                drove_any = true;
            }
        }
        assert!(drove_any);
        assert!(
            !dir.has_active_glide(),
            "manual glide should clear automatically upon convergence"
        );
        let focus = focus_from_observer(&obs);
        assert!(
            hypot2(focus[0] - 45.0, focus[1] - (-30.0)) < 0.25,
            "expected glide to converge to (45, -30), got {:?}",
            focus
        );
        assert!((obs.zoom - (-0.5)).abs() < 0.05);
    }

    #[test]
    fn manual_glide_cancels_on_user_movement() {
        let mut obs = make_observer(0.0, 0.0, 0.0, 0.0);
        let mut dir = CinematicDirector::new();
        dir.glide_to(50.0, 0.0, &obs);

        let snap = DirectorSnapshot::default();
        assert!(dir.step(&snap, 1.0 / 30.0, &mut obs, None));
        assert!(dir.has_active_glide());

        // Simulate user manually panning the camera.
        obs.origin[0] -= 2.0;
        assert!(!dir.step(&snap, 1.0 / 30.0, &mut obs, None));
        assert!(!dir.has_active_glide());
    }

    #[test]
    fn observer_limits_clamping_and_nan_safety() {
        let limits = ObserverLimits {
            half_width: 64.0,
            half_height: 64.0,
            width: 128,
            height: 128,
            margins: [8, 8, 8, 8],
        };
        let mut obs = make_observer(0.0, 0.0, 0.0, 0.0);
        let mut dir = CinematicDirector::new();
        dir.engage(&obs);

        // Extreme out-of-bounds target + NaN unit mixed in.
        let units = vec![
            unit(500.0, -500.0, 0, true),
            unit(502.0, -500.0, 1, true),
            unit(f32::NAN, f32::INFINITY, 0, true),
        ];
        step_ticks(&mut dir, &mut obs, Some(&limits), 0, 180, |_| {
            (units.clone(), vec![], vec![], vec![])
        });

        assert!(obs.origin[0].is_finite());
        assert!(obs.origin[2].is_finite());
        assert!(obs.yaw.is_finite());
        assert!(obs.zoom.is_finite());

        let facing = (obs.yaw - FRAC_PI_2).rem_euclid(TAU);
        let [low_y, low_x, high_y, high_x] = limits.edges(facing);
        let mesh_x = limits.half_width - obs.origin[0];
        let mesh_y = obs.origin[2] + limits.half_height;
        assert!(
            mesh_x >= low_x - 1e-3 && mesh_x <= high_x + 1e-3,
            "mesh_x={mesh_x} outside [{low_x}, {high_x}]"
        );
        assert!(
            mesh_y >= low_y - 1e-3 && mesh_y <= high_y + 1e-3,
            "mesh_y={mesh_y} outside [{low_y}, {high_y}]"
        );
    }

    #[test]
    fn cross_map_drone_arc_pulls_out_mid_flight_and_settles() {
        let mut obs = make_observer(-40.0, 0.0, 0.0, 0.2);
        let mut dir = CinematicDirector::new();
        dir.engage(&obs);

        let fight = vec![unit(40.0, 0.0, 0, true), unit(42.0, 0.0, 1, true)];
        let mut min_zoom_seen = obs.zoom;
        for t in 0..240 {
            let snap = DirectorSnapshot {
                tick: t,
                units: &fight,
                projectiles: &[],
                recent_kills: &[],
                objectives: &[],
            };
            dir.step(&snap, 1.0 / 30.0, &mut obs, None);
            if obs.zoom < min_zoom_seen {
                min_zoom_seen = obs.zoom;
            }
        }

        // Mid-flight drone arc should pull out (more negative zoom) compared to settled close-up.
        assert!(
            min_zoom_seen < obs.zoom - 0.35,
            "expected drone arc mid-flight pullout ({min_zoom_seen}) < settled zoom ({})",
            obs.zoom
        );
    }

    #[test]
    fn contested_objective_attracts_camera_over_uncontested() {
        let mut obs = make_observer(0.0, 0.0, 0.0, 0.0);
        let mut dir = CinematicDirector::new();
        dir.engage(&obs);

        let objs = vec![
            DirectorObjective {
                x: -30.0,
                z: 0.0,
                contested: false,
            },
            DirectorObjective {
                x: 35.0,
                z: 15.0,
                contested: true,
            },
        ];
        step_ticks(&mut dir, &mut obs, None, 0, 150, |_| {
            (vec![], vec![], vec![], objs.clone())
        });
        let focus = focus_from_observer(&obs);
        assert!(
            hypot2(focus[0] - 35.0, focus[1] - 15.0) < 3.0,
            "expected camera on contested objective at (35, 15), got {:?}",
            focus
        );
    }
}
