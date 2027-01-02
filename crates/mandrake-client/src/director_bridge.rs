use mandrake_m3_sim::M3Sim;
use mandrake_sim::Simulation;
use mandrake_tag::mesh::MeshTag;
use mandrake_tfl_sim::TflSim;
use mandrake_view::camera::{ObserverController, ObserverLimits, myth_observer::ObserverAxes};
use mandrake_view::director::{
    CinematicDirector, DirectorKill, DirectorObjective, DirectorProjectile, DirectorSnapshot,
    DirectorUnit,
};

use crate::replay_hud::KillFeedLog;
use crate::tfl_objects::{TFL_CELL_SIZE, WORLD_PER_RENDER_UNIT};

const WORLD_ONE: f32 = 512.0;
const TICKS_PER_SEC: f32 = 30.0;
const RECENT_KILL_WINDOW_TICKS: u32 = 120;
const MAX_RECENT_KILLS: usize = 24;
const MYTH2_MONSTER_DEAD_MODE: u8 = 13;
const MYTH2_MONSTER_INACTIVE_FLAG: u32 = 0x4000_0000;
const TFL_MONSTER_INACTIVE_FLAG: u32 = 0x4000_0000;
const FLAG_HIDDEN_ON_OVERHEAD: u32 = 2;

pub(crate) fn axes_nonzero(axes: ObserverAxes) -> bool {
    axes.forward.abs() > 1e-4
        || axes.left.abs() > 1e-4
        || axes.turn_left.abs() > 1e-4
        || axes.orbit_left.abs() > 1e-4
        || axes.zoom_in.abs() > 1e-4
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DirectorBridge {
    pub(crate) director: CinematicDirector,
    units: Vec<DirectorUnit>,
    projectiles: Vec<DirectorProjectile>,
    recent_kills: Vec<DirectorKill>,
    objectives: Vec<DirectorObjective>,
}

impl DirectorBridge {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.director.is_enabled()
    }

    #[cfg(test)]
    pub(crate) fn has_active_glide(&self) -> bool {
        self.director.has_active_glide()
    }

    pub(crate) fn is_active(&self) -> bool {
        self.director.is_enabled() || self.director.has_active_glide()
    }

    pub(crate) fn engage(&mut self, observer: &ObserverController) {
        self.director.engage(observer);
    }

    pub(crate) fn disengage(&mut self) {
        self.director.disengage();
        self.director.cancel_glide();
    }

    pub(crate) fn toggle(&mut self, observer: &ObserverController) -> bool {
        self.director.toggle(observer)
    }

    pub(crate) fn direct_or_glide(
        &mut self,
        wx: f32,
        wz: f32,
        current_tick: u32,
        observer: &ObserverController,
    ) -> bool {
        if self.director.is_enabled() {
            self.director.direct_to(wx, wz, current_tick, observer);
            true
        } else {
            self.director.glide_to(wx, wz, observer);
            false
        }
    }

    pub(crate) fn step_myth2(
        &mut self,
        sim: &Simulation,
        mesh: &MeshTag,
        kill_feed: Option<&KillFeedLog>,
        dt_secs: f32,
        observer: &mut ObserverController,
        limits: Option<&ObserverLimits>,
    ) -> bool {
        if !self.is_active() {
            return false;
        }
        let tick = sim.current_tick;
        if self.director.is_enabled() {
            self.fill_myth2_snapshot(sim, mesh, kill_feed);
        }
        let snapshot = DirectorSnapshot {
            tick,
            units: &self.units,
            projectiles: &self.projectiles,
            recent_kills: &self.recent_kills,
            objectives: &self.objectives,
        };
        self.director.step(&snapshot, dt_secs, observer, limits)
    }

    pub(crate) fn step_tfl(
        &mut self,
        sim: &TflSim,
        cells: (u32, u32),
        kill_feed: Option<&KillFeedLog>,
        dt_secs: f32,
        observer: &mut ObserverController,
        limits: Option<&ObserverLimits>,
    ) -> bool {
        if !self.is_active() {
            return false;
        }
        let tick = sim.tick;
        if self.director.is_enabled() {
            self.fill_tfl_snapshot(sim, cells.0, cells.1, kill_feed);
        }
        let snapshot = DirectorSnapshot {
            tick,
            units: &self.units,
            projectiles: &self.projectiles,
            recent_kills: &self.recent_kills,
            objectives: &self.objectives,
        };
        self.director.step(&snapshot, dt_secs, observer, limits)
    }

    pub(crate) fn step_m3(
        &mut self,
        sim: &M3Sim,
        cells: (u16, u16),
        kill_feed: Option<&KillFeedLog>,
        dt_secs: f32,
        observer: &mut ObserverController,
        limits: Option<&ObserverLimits>,
    ) -> bool {
        if !self.is_active() {
            return false;
        }
        let tick = sim.tick;
        if self.director.is_enabled() {
            self.fill_m3_snapshot(sim, cells.0, cells.1, kill_feed);
        }
        let snapshot = DirectorSnapshot {
            tick,
            units: &self.units,
            projectiles: &self.projectiles,
            recent_kills: &self.recent_kills,
            objectives: &self.objectives,
        };
        self.director.step(&snapshot, dt_secs, observer, limits)
    }

    fn clear_scratch(&mut self) {
        self.units.clear();
        self.projectiles.clear();
        self.recent_kills.clear();
        self.objectives.clear();
    }

    fn push_recent_kills(
        &mut self,
        kill_feed: Option<&KillFeedLog>,
        current_tick: u32,
        half_w: f32,
        half_d: f32,
        cell_scale: f32,
    ) {
        let Some(feed) = kill_feed else {
            return;
        };
        for entry in feed.recent_up_to(current_tick, MAX_RECENT_KILLS) {
            if current_tick.saturating_sub(entry.tick) > RECENT_KILL_WINDOW_TICKS {
                continue;
            }
            let Some(pos) = entry.world_pos else {
                continue;
            };
            let x = half_w - pos[0] * cell_scale;
            let z = pos[2] * cell_scale - half_d;
            if x.is_finite() && z.is_finite() {
                self.recent_kills.push(DirectorKill {
                    x,
                    z,
                    tick: entry.tick,
                    high_value: false,
                });
            }
        }
    }

    fn fill_myth2_snapshot(
        &mut self,
        sim: &Simulation,
        mesh: &MeshTag,
        kill_feed: Option<&KillFeedLog>,
    ) {
        self.clear_scratch();
        let half_w = f32::from(mesh.cell_width) * 0.5;
        let half_d = f32::from(mesh.cell_height) * 0.5;
        let world = &sim.engine;

        for (idx, m) in world.monsters.iter().enumerate() {
            if m.identifier == 0
                || m.mode == MYTH2_MONSTER_DEAD_MODE
                || m.ambient.is_some()
                || (m.flags & MYTH2_MONSTER_INACTIVE_FLAG) != 0
            {
                continue;
            }
            let x = half_w - m.position.0 as f32 / WORLD_ONE;
            let z = m.position.1 as f32 / WORLD_ONE - half_d;
            let vx = -(m.object.velocity[0] as f32 / WORLD_ONE) * TICKS_PER_SEC;
            let vz = (m.object.velocity[1] as f32 / WORLD_ONE) * TICKS_PER_SEC;
            let combat = world.combat(idx);
            let attacking = matches!(m.mode, 3..=6) || combat.target > 0;
            let health_frac = if m.object.max_vitality > 0 {
                (m.object.vitality as f32 / m.object.max_vitality as f32).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let damaged_recently = health_frac < 0.99;
            self.units.push(DirectorUnit {
                x,
                z,
                vx,
                vz,
                team: m.team,
                attacking,
                damaged_recently,
                health_frac,
                value: 1.0,
            });
        }

        for p in &world.projectiles {
            if p.identifier == 0 {
                continue;
            }
            let x = half_w - p.position.0 as f32 / WORLD_ONE;
            let z = p.position.1 as f32 / WORLD_ONE - half_d;
            self.projectiles.push(DirectorProjectile {
                x,
                z,
                explosive: p.charge_time > 0,
            });
        }

        for flag in world.flag_data.records.iter().flatten() {
            if (flag.flags & FLAG_HIDDEN_ON_OVERHEAD) != 0 {
                continue;
            }
            let x = half_w - flag.position.0 as f32 / WORLD_ONE;
            let z = flag.position.1 as f32 / WORLD_ONE - half_d;
            self.objectives.push(DirectorObjective {
                x,
                z,
                contested: flag.team < 0,
            });
        }

        self.push_recent_kills(kill_feed, sim.current_tick, half_w, half_d, 1.0);
    }

    fn fill_tfl_snapshot(
        &mut self,
        sim: &TflSim,
        cell_width: u32,
        cell_height: u32,
        kill_feed: Option<&KillFeedLog>,
    ) {
        self.clear_scratch();
        let half_w = cell_width as f32 * TFL_CELL_SIZE * 0.5;
        let half_d = cell_height as f32 * TFL_CELL_SIZE * 0.5;

        for m in &sim.monsters {
            if m.identifier == 0 || m.vitality <= 0 || (m.flags & TFL_MONSTER_INACTIVE_FLAG) != 0 {
                continue;
            }
            let Some(o) = sim.objects.get(m.object) else {
                continue;
            };
            let x = half_w - o.x as f32 / WORLD_PER_RENDER_UNIT;
            let z = o.y as f32 / WORLD_PER_RENDER_UNIT - half_d;
            let vx = -(o.velocity[0] as f32 / WORLD_PER_RENDER_UNIT) * TICKS_PER_SEC;
            let vz = (o.velocity[1] as f32 / WORLD_PER_RENDER_UNIT) * TICKS_PER_SEC;
            let attacking = m.attack_ticks > 0 || matches!(m.action, 2 | 3) || m.target >= 0;
            let health_frac = if m.max_vitality > 0 {
                (f32::from(m.vitality) / f32::from(m.max_vitality)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let damaged_recently = health_frac < 0.99;
            self.units.push(DirectorUnit {
                x,
                z,
                vx,
                vz,
                team: m.team,
                attacking,
                damaged_recently,
                health_frac,
                value: 1.0,
            });
        }

        for (_, p) in sim.projectiles.iter() {
            let Some(o) = sim.objects.get(p.object) else {
                continue;
            };
            let x = half_w - o.x as f32 / WORLD_PER_RENDER_UNIT;
            let z = o.y as f32 / WORLD_PER_RENDER_UNIT - half_d;
            self.projectiles.push(DirectorProjectile {
                x,
                z,
                explosive: false,
            });
        }

        for (_, flag) in sim.flags.iter() {
            if (flag.flags & FLAG_HIDDEN_ON_OVERHEAD) != 0 {
                continue;
            }
            let Some(o) = sim.objects.get(flag.object) else {
                continue;
            };
            let x = half_w - o.x as f32 / WORLD_PER_RENDER_UNIT;
            let z = o.y as f32 / WORLD_PER_RENDER_UNIT - half_d;
            self.objectives.push(DirectorObjective {
                x,
                z,
                contested: flag.team < 0,
            });
        }

        self.push_recent_kills(kill_feed, sim.tick, half_w, half_d, TFL_CELL_SIZE);
    }

    fn fill_m3_snapshot(
        &mut self,
        sim: &M3Sim,
        cell_width: u16,
        cell_height: u16,
        kill_feed: Option<&KillFeedLog>,
    ) {
        self.clear_scratch();
        let half_w = f32::from(cell_width) * 0.5;
        let half_d = f32::from(cell_height) * 0.5;

        for m in &sim.monsters {
            if !m.alive
                || m.identifier == 0
                || (m.flags & mandrake_m3_sim::monsters::MONS_FLAG_INACTIVE) != 0
            {
                continue;
            }
            let Some(o) = sim.objects.get(m.object_index) else {
                continue;
            };
            let x = half_w - o.x as f32 / WORLD_ONE;
            let z = o.y as f32 / WORLD_ONE - half_d;
            let vx = -(o.vx as f32 / WORLD_ONE) * TICKS_PER_SEC;
            let vz = (o.vy as f32 / WORLD_ONE) * TICKS_PER_SEC;
            let attacking = m.attack_cooldown > 0 || m.attack_target_pos.is_some();
            let health_frac = if o.max_vitality > 0 {
                (f32::from(o.vitality) / f32::from(o.max_vitality)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let damaged_recently = m.last_attacker.is_some() || m.damage_taken > 0;
            self.units.push(DirectorUnit {
                x,
                z,
                vx,
                vz,
                team: m.team,
                attacking,
                damaged_recently,
                health_frac,
                value: 1.0,
            });
        }

        for p in &sim.projectiles {
            if !p.alive {
                continue;
            }
            let Some(o) = sim.objects.get(p.object_index) else {
                continue;
            };
            let x = half_w - o.x as f32 / WORLD_ONE;
            let z = o.y as f32 / WORLD_ONE - half_d;
            self.projectiles.push(DirectorProjectile {
                x,
                z,
                explosive: p.lightning.is_some(),
            });
        }

        for flag in &sim.mp_state.flags.records {
            if (flag.flags & FLAG_HIDDEN_ON_OVERHEAD) != 0 {
                continue;
            }
            let (fx, fy) = sim
                .objects
                .get(flag.object_index)
                .filter(|o| (o.flags & mandrake_m3_sim::physics::OBJ_FLAG_INACTIVE) == 0)
                .map_or((flag.x, flag.y), |o| (o.x, o.y));
            let x = half_w - fx as f32 / WORLD_ONE;
            let z = fy as f32 / WORLD_ONE - half_d;
            self.objectives.push(DirectorObjective {
                x,
                z,
                contested: flag.team < 0,
            });
        }

        self.push_recent_kills(kill_feed, sim.tick, half_w, half_d, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay_hud::KillFeedEntry;

    fn test_observer() -> ObserverController {
        let mut obs = ObserverController::from_camera(&mandrake_view::camera::Camera::default());
        obs.origin = [0.0, 10.0, 0.0];
        obs.yaw = 0.0;
        obs.zoom = 0.0;
        obs
    }

    #[test]
    fn direct_or_glide_dispatches_to_direct_when_enabled_and_glide_when_disabled() {
        let mut bridge = DirectorBridge::new();
        let mut obs = test_observer();

        assert!(!bridge.is_enabled());
        assert!(!bridge.has_active_glide());

        // Disabled -> starts one-shot manual glide without enabling Auto-Cam.
        let directed = bridge.direct_or_glide(24.0, -18.0, 100, &obs);
        assert!(!directed);
        assert!(!bridge.is_enabled());
        assert!(bridge.has_active_glide());
        assert!(bridge.is_active());

        // Manual override disengages both Auto-Cam and active glide.
        bridge.disengage();
        assert!(!bridge.is_enabled());
        assert!(!bridge.has_active_glide());
        assert!(!bridge.is_active());

        // Enabled -> direct_or_glide queues commentator cue and keeps Auto-Cam enabled.
        bridge.engage(&obs);
        assert!(bridge.is_enabled());
        let directed = bridge.direct_or_glide(30.0, 12.0, 200, &obs);
        assert!(directed);
        assert!(bridge.is_enabled());
        assert!(!bridge.has_active_glide());

        // Stepping moves observer smoothly toward the commentator cue without NaNs.
        let snap = DirectorSnapshot {
            tick: 205,
            ..Default::default()
        };
        for _ in 0..30 {
            assert!(bridge.director.step(&snap, 1.0 / 60.0, &mut obs, None));
        }
        assert!(obs.origin[0].is_finite() && obs.origin[2].is_finite());
        assert!(obs.origin[0].abs() > 1.0 || obs.origin[2].abs() > 1.0);

        // Disengaging clears everything immediately.
        bridge.disengage();
        assert!(!bridge.is_enabled());
        assert!(!bridge.is_active());
    }

    #[test]
    fn recent_kills_convert_cell_coordinates_into_observer_world_space() {
        let mut bridge = DirectorBridge::new();
        let mut feed = KillFeedLog::new();
        feed.record(KillFeedEntry {
            tick: 150,
            victim_id: 1,
            victim_name: std::sync::Arc::from("Thrall"),
            victim_team: 1,
            victim_color: [200, 40, 40],
            killer_name: Some(std::sync::Arc::from("Warrior")),
            killer_team: Some(0),
            killer_color: Some([40, 120, 220]),
            world_pos: Some([20.0, 1.0, 30.0]),
        });
        // Too old (older than 120 ticks at tick 200 -> 50 is age 150) should be skipped.
        feed.record(KillFeedEntry {
            tick: 50,
            victim_id: 2,
            victim_name: std::sync::Arc::from("Old Thrall"),
            victim_team: 1,
            victim_color: [200, 40, 40],
            killer_name: None,
            killer_team: None,
            killer_color: None,
            world_pos: Some([10.0, 0.0, 10.0]),
        });

        bridge.push_recent_kills(Some(&feed), 200, 64.0, 64.0, 1.0);
        assert_eq!(bridge.recent_kills.len(), 1);
        assert!((bridge.recent_kills[0].x - 44.0).abs() < 1e-4);
        assert!((bridge.recent_kills[0].z - (-34.0)).abs() < 1e-4);
        assert_eq!(bridge.recent_kills[0].tick, 150);

        // TFL cell_scale = 2.0 (TFL_CELL_SIZE) with half_w = 128.0.
        bridge.recent_kills.clear();
        bridge.push_recent_kills(Some(&feed), 200, 128.0, 128.0, TFL_CELL_SIZE);
        assert_eq!(bridge.recent_kills.len(), 1);
        assert!((bridge.recent_kills[0].x - 88.0).abs() < 1e-4);
        assert!((bridge.recent_kills[0].z - (-68.0)).abs() < 1e-4);
    }

    #[test]
    fn axes_nonzero_detects_any_manual_camera_input() {
        assert!(!axes_nonzero(ObserverAxes::default()));
        assert!(axes_nonzero(ObserverAxes {
            forward: 1.0,
            ..Default::default()
        }));
        assert!(axes_nonzero(ObserverAxes {
            orbit_left: -0.5,
            ..Default::default()
        }));
        assert!(axes_nonzero(ObserverAxes {
            zoom_in: 1.0,
            ..Default::default()
        }));
    }
}
