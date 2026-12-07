use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use mandrake_m3_sim::{M3DeathVisualEvent, M3Sim, M3SimCheckpoint, M3SimSnapshot};
use tracing::info;

use crate::clock::Instant;
use crate::game_speed::GAME_SPEEDS;
use crate::replay_hud::{
    KillFeedEntry, ReplayHudAction, ReplayStatsSnapshot, ReplayTheater, TeamArmyRow,
};

use super::game_scene::M3WindowApp;
use super::hud_sync::{M3CasualtyTracker, subtitle_tracker_from_snapshot};

const SEEK_FRAME_BUDGET: Duration = Duration::from_millis(16);

const FALLBACK_TEAM_COLORS: [[u8; 3]; 8] = [
    [72, 136, 224],
    [212, 68, 60],
    [76, 176, 92],
    [220, 176, 60],
    [176, 96, 212],
    [68, 192, 196],
    [228, 128, 56],
    [196, 196, 196],
];

const ENEMY_TEAM_COLOR: [u8; 3] = [204, 68, 58];
const MIN_REPLAY_SPEED_INDEX: usize = 3;
const MAX_REPLAY_SPEED_INDEX: usize = 9;

#[derive(Clone, Debug)]
pub(super) struct M3AliveMonsterInfo {
    pub(super) monster_index: usize,
    pub(super) name: String,
    pub(super) team: i16,
    pub(super) color: [u8; 3],
    pub(super) world_pos: [f32; 3],
}

#[derive(Default)]
pub(super) struct M3ReplayTracker {
    pub(super) alive_monsters: HashMap<i16, M3AliveMonsterInfo>,
}

pub(super) fn m3_recording_total_ticks(sim: &M3Sim) -> u32 {
    let last_cmd = sim.data.film.tick_commands.last().map_or(0, |tc| tc.tick);
    sim.data.film.header.end_tick.max(last_cmd)
}

pub(super) fn new_m3_replay_theater(sim: &M3Sim) -> ReplayTheater<M3SimCheckpoint> {
    let mut theater = ReplayTheater::new(m3_recording_total_ticks(sim));
    theater
        .checkpoints
        .capture_if_due(sim.tick, || sim.checkpoint());
    theater
}

fn m3_team_color_rgb8(sim: &M3Sim, team_index: i16) -> [u8; 3] {
    if team_index < 0 {
        return ENEMY_TEAM_COLOR;
    }
    for p in &sim.data.film.header.players {
        if p.team == team_index && !p.is_observer() {
            let rgb = [
                (p.primary_color[0] >> 8) as u8,
                (p.primary_color[1] >> 8) as u8,
                (p.primary_color[2] >> 8) as u8,
            ];
            if rgb != [0, 0, 0] {
                return rgb;
            }
        }
    }
    FALLBACK_TEAM_COLORS[(team_index as usize) % FALLBACK_TEAM_COLORS.len()]
}

fn m3_team_display_label(sim: &M3Sim, team_index: i16) -> String {
    if team_index < 0 {
        return "Enemy".to_owned();
    }
    let mut team_players = sim
        .data
        .film
        .header
        .players
        .iter()
        .filter(|p| p.team == team_index && !p.is_observer());
    if let Some(first) = team_players.next() {
        let multi = team_players.next().is_some();
        let preferred = if multi && !first.team_name.trim().is_empty() {
            first.team_name.trim()
        } else if !first.name.trim().is_empty() {
            first.name.trim()
        } else {
            first.team_name.trim()
        };
        if !preferred.is_empty() {
            return preferred.to_owned();
        }
        if first.is_computer() {
            return "Enemy".to_owned();
        }
    }
    if !sim.is_network_game() && sim.data.film.header.mode != 1 && team_index != 0 {
        return "Enemy".to_owned();
    }
    format!("Team {}", team_index + 1)
}

fn is_tracked_m3_sim_monster(sim: &M3Sim, m: &mandrake_m3_sim::setup::M3Monster) -> bool {
    if m.identifier == 0 || !m.alive {
        return false;
    }
    let active = sim
        .objects
        .get(m.object_index)
        .is_some_and(|o| (o.flags & mandrake_m3_sim::physics::OBJ_FLAG_INACTIVE) == 0);
    if !active {
        return false;
    }
    let is_ambient = sim
        .data
        .monster_defs
        .get(&m.monster_tag)
        .is_some_and(|d| d.is_ambient() || d.monster_class() == 6);
    !is_ambient
}

pub(super) fn build_m3_stats_snapshot(
    sim: &M3Sim,
    latest_snapshot: Option<&M3SimSnapshot>,
) -> ReplayStatsSnapshot {
    let report = sim.carnage_report();
    let mut live_by_team: BTreeMap<i16, u32> = BTreeMap::new();
    if let Some(snap) = latest_snapshot {
        for m in &snap.monsters {
            if m.active && m.alive && !m.is_ambient {
                *live_by_team.entry(m.team_index).or_insert(0) += 1;
            }
        }
    } else {
        for m in &sim.monsters {
            if is_tracked_m3_sim_monster(sim, m) {
                *live_by_team.entry(m.team).or_insert(0) += 1;
            }
        }
    }

    let mut rows = Vec::new();
    let mut seen_teams = HashSet::new();

    for t in &report.teams {
        let live = live_by_team
            .get(&t.team_index)
            .copied()
            .unwrap_or(t.units_alive);
        let losses = t.casualties;
        let total_units = (live + losses).max(t.units_total);
        if total_units == 0 && t.kills == 0 && losses == 0 {
            continue;
        }
        seen_teams.insert(t.team_index);
        rows.push(TeamArmyRow {
            team_index: t.team_index,
            team_name: m3_team_display_label(sim, t.team_index),
            color: m3_team_color_rgb8(sim, t.team_index),
            alive_units: live,
            total_units,
            kills: t.kills,
            losses,
            damage_dealt: t.damage_dealt,
            damage_taken: t.damage_taken,
        });
    }

    for (team_index, live) in live_by_team {
        if seen_teams.contains(&team_index) || live == 0 {
            continue;
        }
        let st = sim.team_stats.get(&team_index).copied().unwrap_or_default();
        let total_units = live + st.casualties;
        rows.push(TeamArmyRow {
            team_index,
            team_name: m3_team_display_label(sim, team_index),
            color: m3_team_color_rgb8(sim, team_index),
            alive_units: live,
            total_units,
            kills: st.kills,
            losses: st.casualties,
            damage_dealt: st.damage_dealt,
            damage_taken: st.damage_taken,
        });
    }

    ReplayStatsSnapshot {
        current_tick: sim.tick,
        teams: rows,
    }
}

impl M3WindowApp {
    pub(super) fn replay_theater_visible(&self) -> bool {
        self.is_replay
            && self.net.is_none()
            && self
                .replay_theater
                .as_ref()
                .is_some_and(|t| t.state.visible)
    }

    pub(super) fn is_replay_seeking(&self) -> bool {
        self.is_replay
            && self.net.is_none()
            && self
                .replay_theater
                .as_ref()
                .is_some_and(|t| t.pending_seek_target.is_some())
    }

    pub(super) fn sync_replay_theater_playback(&mut self) {
        if !self.is_replay || self.net.is_some() {
            return;
        }
        let tick = self.sim.as_ref().map_or(self.sim_tick, |s| s.tick);
        let paused = self.hud_state.paused || self.speed_index == 0;
        let speed_index = self.speed_index as i16;
        if let Some(theater) = self.replay_theater.as_mut() {
            theater.sync_playback(tick, paused, speed_index);
        }
    }

    pub(super) fn toggle_replay_hud(&mut self) {
        if !self.is_replay || self.net.is_some() {
            return;
        }
        let Some(theater) = self.replay_theater.as_mut() else {
            return;
        };
        theater.state.toggle_visible();
        let visible = theater.state.visible;
        info!(
            "Myth III film theater HUD {}",
            if visible { "shown" } else { "hidden" }
        );
        if visible {
            self.sync_replay_theater_playback();
            if self
                .replay_theater
                .as_ref()
                .is_some_and(|t| t.state.stats_open)
                && let Some(sim) = self.sim.as_ref()
            {
                let snapshot = build_m3_stats_snapshot(sim, self.latest_snapshot.as_ref());
                if let Some(theater) = self.replay_theater.as_mut() {
                    theater.stats = snapshot;
                }
            }
        }
    }

    pub(super) fn handle_replay_hud_action(&mut self, action: ReplayHudAction) {
        if !self.is_replay || self.net.is_some() || self.replay_theater.is_none() {
            return;
        }
        match action {
            ReplayHudAction::TogglePause => {
                self.hud_state.paused = !self.hud_state.paused;
                if self.hud_state.paused {
                    self.hud_state.hints_open = false;
                }
                crate::crash_report::set_pause_and_speed(
                    self.hud_state.paused,
                    Some(f32::from(GAME_SPEEDS[self.speed_index]) / 256.0),
                );
                self.sync_replay_theater_playback();
            }
            ReplayHudAction::SetSpeedIndex(idx) => {
                let clamped = (idx as usize).clamp(
                    MIN_REPLAY_SPEED_INDEX,
                    MAX_REPLAY_SPEED_INDEX.min(GAME_SPEEDS.len().saturating_sub(1)),
                );
                self.speed_index = clamped;
                self.speed_accum = 0;
                crate::crash_report::set_pause_and_speed(
                    self.hud_state.paused,
                    Some(f32::from(GAME_SPEEDS[self.speed_index]) / 256.0),
                );
                self.sync_replay_theater_playback();
            }
            ReplayHudAction::SeekToTick(target) => {
                if let Some(theater) = self.replay_theater.as_mut() {
                    theater.request_seek(target);
                }
            }
            ReplayHudAction::ToggleStatsPanel => {
                if self
                    .replay_theater
                    .as_ref()
                    .is_some_and(|t| t.state.stats_open)
                    && let Some(sim) = self.sim.as_ref()
                {
                    let snapshot = build_m3_stats_snapshot(sim, self.latest_snapshot.as_ref());
                    if let Some(theater) = self.replay_theater.as_mut() {
                        theater.stats = snapshot;
                    }
                }
            }
            ReplayHudAction::Hide => {}
        }
    }

    pub(super) fn replay_hud_on_move(&mut self, x: f32, y: f32, size: (u32, u32)) -> bool {
        if !self.replay_theater_visible() {
            return false;
        }
        let ui = self.ui_for_size(size);
        let (lx, ly) = ui.to_logical(x, y);
        let (vw, vh) = (ui.logical.0 as i32, ui.logical.1 as i32);
        let (action, consumed) = {
            let Some(theater) = self.replay_theater.as_mut() else {
                return false;
            };
            let action = theater.state.on_pointer_move(lx as f32, ly as f32, vw, vh);
            let consumed = theater.state.dragging_scrub
                || theater.state.contains_point(lx as f32, ly as f32, vw, vh);
            (action, consumed)
        };
        if let Some(action) = action {
            self.handle_replay_hud_action(action);
        }
        consumed
    }

    pub(super) fn replay_hud_on_left_down(&mut self, x: f32, y: f32, size: (u32, u32)) -> bool {
        if !self.replay_theater_visible() {
            return false;
        }
        let ui = self.ui_for_size(size);
        let (lx, ly) = ui.to_logical(x, y);
        let (vw, vh) = (ui.logical.0 as i32, ui.logical.1 as i32);
        let (consumed, action) = {
            let Some(theater) = self.replay_theater.as_mut() else {
                return false;
            };
            theater.state.on_pointer_down(lx as f32, ly as f32, vw, vh)
        };
        if let Some(action) = action {
            self.handle_replay_hud_action(action);
        }
        consumed
    }

    pub(super) fn replay_hud_on_left_up(&mut self) -> bool {
        if !self.is_replay || self.net.is_some() {
            return false;
        }
        self.replay_theater
            .as_mut()
            .is_some_and(|theater| theater.state.on_pointer_up())
    }

    pub(super) fn replay_hud_contains(&self, x: f32, y: f32, size: (u32, u32)) -> bool {
        if !self.replay_theater_visible() {
            return false;
        }
        let ui = self.ui_for_size(size);
        let (lx, ly) = ui.to_logical(x, y);
        let (vw, vh) = (ui.logical.0 as i32, ui.logical.1 as i32);
        self.replay_theater
            .as_ref()
            .is_some_and(|t| t.state.contains_point(lx as f32, ly as f32, vw, vh))
    }

    pub(super) fn sync_replay_theater_for_render(&mut self) {
        if !self.is_replay || self.net.is_some() {
            return;
        }
        let Some((visible, stats_open, stats_tick, stats_empty)) =
            self.replay_theater.as_ref().map(|t| {
                (
                    t.state.visible,
                    t.state.stats_open,
                    t.stats.current_tick,
                    t.stats.teams.is_empty(),
                )
            })
        else {
            return;
        };
        if !visible {
            return;
        }
        self.sync_replay_theater_playback();
        let cur_tick = self.sim.as_ref().map_or(self.sim_tick, |s| s.tick);
        if stats_open
            && (stats_tick != cur_tick || stats_empty)
            && let Some(sim) = self.sim.as_ref()
        {
            let snapshot = build_m3_stats_snapshot(sim, self.latest_snapshot.as_ref());
            if let Some(theater) = self.replay_theater.as_mut() {
                theater.stats = snapshot;
            }
        }
    }

    pub(super) fn maybe_capture_m3_checkpoint(&mut self) {
        if !self.is_replay || self.net.is_some() || self.replay_theater.is_none() {
            return;
        }
        let Some(sim) = self.sim.as_ref() else {
            return;
        };
        let tick = sim.tick;
        let should_capture = self
            .replay_theater
            .as_ref()
            .is_some_and(|t| t.checkpoints.should_capture(tick));
        if should_capture {
            let cp = sim.checkpoint();
            if let Some(theater) = self.replay_theater.as_mut() {
                theater.checkpoints.insert(tick, cp);
            }
        }
        self.sync_replay_theater_playback();
    }

    fn snapshot_m3_alive_monsters(&self) -> HashMap<i16, M3AliveMonsterInfo> {
        let Some(sim) = self.sim.as_ref() else {
            return HashMap::new();
        };
        let mut out = HashMap::new();
        for (mi, m) in sim.monsters.iter().enumerate() {
            if !is_tracked_m3_sim_monster(sim, m) {
                continue;
            }
            let name = self
                .unit_names
                .get(&m.monster_tag)
                .filter(|e| !e.singular.is_empty())
                .map(|e| e.singular.clone())
                .unwrap_or_else(|| m.unit_tag.as_str().trim().to_owned());
            let color = m3_team_color_rgb8(sim, m.team);
            let world_pos = sim.objects.get(m.object_index).map_or([0.0; 3], |o| {
                [o.x as f32 / 512.0, o.z as f32 / 512.0, o.y as f32 / 512.0]
            });
            out.insert(
                m.identifier,
                M3AliveMonsterInfo {
                    monster_index: mi,
                    name,
                    team: m.team,
                    color,
                    world_pos,
                },
            );
        }
        out
    }

    pub(super) fn reseed_m3_alive_monsters(&mut self) {
        if !self.is_replay || self.net.is_some() || self.replay_theater.is_none() {
            return;
        }
        self.replay_tracker.alive_monsters = self.snapshot_m3_alive_monsters();
    }

    pub(super) fn record_m3_kills(&mut self, deaths: &[M3DeathVisualEvent]) {
        if !self.is_replay || self.net.is_some() || self.replay_theater.is_none() {
            return;
        }
        let curr_alive = self.snapshot_m3_alive_monsters();
        let prev_alive = std::mem::replace(&mut self.replay_tracker.alive_monsters, curr_alive);
        let curr_alive = &self.replay_tracker.alive_monsters;
        let current_tick = self.sim.as_ref().map_or(self.sim_tick, |s| s.tick);

        let mut recorded_victims: HashSet<i16> = HashSet::new();
        let mut new_entries: Vec<KillFeedEntry> = Vec::new();

        for ev in deaths {
            let Some((&victim_id, info)) = prev_alive
                .iter()
                .find(|(_, info)| info.monster_index == ev.monster_index)
                .or_else(|| {
                    curr_alive
                        .iter()
                        .find(|(_, info)| info.monster_index == ev.monster_index)
                })
            else {
                continue;
            };
            recorded_victims.insert(victim_id);
            new_entries.push(KillFeedEntry {
                tick: ev.tick,
                victim_id: victim_id as u16 as u32,
                victim_name: info.name.clone(),
                victim_team: info.team,
                victim_color: info.color,
                killer_name: None,
                killer_team: None,
                killer_color: None,
                world_pos: Some(info.world_pos),
            });
        }

        let mut disappeared: Vec<(i16, &M3AliveMonsterInfo)> = prev_alive
            .iter()
            .filter(|&(&id, _)| !curr_alive.contains_key(&id) && !recorded_victims.contains(&id))
            .map(|(&id, info)| (id, info))
            .collect();
        disappeared.sort_unstable_by_key(|&(id, _)| id);

        for (victim_id, info) in disappeared {
            new_entries.push(KillFeedEntry {
                tick: current_tick,
                victim_id: victim_id as u16 as u32,
                victim_name: info.name.clone(),
                victim_team: info.team,
                victim_color: info.color,
                killer_name: None,
                killer_team: None,
                killer_color: None,
                world_pos: Some(info.world_pos),
            });
        }

        if let Some(theater) = self.replay_theater.as_mut() {
            for entry in new_entries {
                theater.kill_feed.record(entry);
            }
        }
    }

    pub(super) fn step_replay_seek(&mut self, budget: Duration) -> bool {
        if !self.is_replay || self.net.is_some() {
            return true;
        }
        let Some(target_tick) = self
            .replay_theater
            .as_ref()
            .and_then(|t| t.pending_seek_target)
        else {
            return true;
        };
        let started = Instant::now();
        let Some(current_tick) = self.sim.as_ref().map(|s| s.tick) else {
            if let Some(theater) = self.replay_theater.as_mut() {
                theater.clear_seek();
            }
            return true;
        };

        if current_tick == target_tick {
            if let Some(theater) = self.replay_theater.as_mut() {
                theater.clear_seek();
            }
            self.sync_replay_theater_playback();
            return true;
        }

        let restore_choice = self.replay_theater.as_ref().and_then(|t| {
            let (cp_tick, cp) = t.checkpoints.nearest_at_or_before(target_tick)?;
            let need_restore = target_tick < current_tick || cp_tick > current_tick;
            need_restore.then(|| (cp_tick, cp.clone()))
        });

        let mut jumped = false;
        if let Some((cp_tick, cp)) = restore_choice {
            let rewound = cp_tick < current_tick;
            self.audio.stop_all();
            if let Some(sim) = self.sim.as_mut() {
                sim.restore_checkpoint(&cp);
                let _ = sim.drain_sound_events();
                let _ = sim.drain_narration_events();
                let _ = sim.drain_blood_marks();
                let _ = sim.drain_ground_stains();
                let _ = sim.drain_death_events();
                let _ = sim.drain_explosion_events();
            }
            self.resync_after_jump(rewound);
            jumped = true;
        }

        let mut stepped: u32 = 0;
        let mut stopped = false;
        while let Some(s) = self.sim.as_ref() {
            let (cur, end_tick) = (s.tick, s.data.film.header.end_tick);
            if cur >= target_tick || cur >= end_tick {
                break;
            }
            if stepped > 0 && started.elapsed() >= budget {
                break;
            }
            let deaths = match self.sim.as_mut() {
                Some(sim) => match sim.step() {
                    Ok(()) => {
                        let _ = sim.drain_sound_events();
                        let _ = sim.drain_narration_events();
                        self.pending_blood_marks.extend(sim.drain_blood_marks());
                        self.pending_ground_stains.extend(sim.drain_ground_stains());
                        let deaths = sim.drain_death_events();
                        let _ = sim.drain_explosion_events();
                        self.sim_tick = sim.tick;
                        deaths
                    }
                    Err(_) => {
                        stopped = true;
                        break;
                    }
                },
                None => break,
            };
            self.record_m3_kills(&deaths);
            self.maybe_capture_m3_checkpoint();
            stepped += 1;
        }

        if stepped > 0
            && let Some(sim) = self.sim.as_ref()
        {
            let snap = sim.snapshot();
            self.sim_tick = snap.tick;
            self.casualty_tracker.observe_snapshot(&snap, 0);
            self.prev_snapshot = None;
            self.latest_snapshot = Some(snap);
            self.snapshot_rev = self.snapshot_rev.wrapping_add(1).max(1);
        }

        let (cur, end_tick) = self.sim.as_ref().map_or((target_tick, target_tick), |s| {
            (s.tick, s.data.film.header.end_tick)
        });
        let done = cur >= target_tick || cur >= end_tick || stopped;
        if done {
            if let Some(theater) = self.replay_theater.as_mut() {
                theater.clear_seek();
            }
            self.speed_accum = 0;
            if jumped || stepped > 0 {
                self.sync_hud_from_snapshot();
            }
            if self
                .replay_theater
                .as_ref()
                .is_some_and(|t| t.state.stats_open)
                && let Some(sim) = self.sim.as_ref()
            {
                let snapshot = build_m3_stats_snapshot(sim, self.latest_snapshot.as_ref());
                if let Some(theater) = self.replay_theater.as_mut() {
                    theater.stats = snapshot;
                }
            }
        }
        self.sync_replay_theater_playback();
        done
    }

    pub(super) fn step_replay_seek_budgeted(&mut self) -> bool {
        self.step_replay_seek(SEEK_FRAME_BUDGET)
    }

    fn resync_after_jump(&mut self, rewound: bool) {
        self.pending_blood_marks.clear();
        self.pending_ground_stains.clear();
        if let Some(rm) = self.ragdolls.as_mut() {
            rm.clear();
        }
        self.ground_markers.clear_timed();
        self.ground_markers.clear_preview();
        self.end_game = None;
        self.exit = false;
        self.speed_accum = 0;
        self.selected_unit_ids.clear();
        self.hovered_monster_id = None;
        if let Some(sim) = self.sim.as_ref() {
            self.sim_tick = sim.tick;
            let snap = sim.snapshot();
            self.subtitle_tracker = subtitle_tracker_from_snapshot(&self.map.archive, &snap);
            self.casualty_tracker = M3CasualtyTracker::default();
            self.casualty_tracker.observe_snapshot(&snap, 0);
            self.prev_snapshot = None;
            self.latest_snapshot = Some(snap);
            self.snapshot_rev = self.snapshot_rev.wrapping_add(1).max(1);
        }
        if rewound {
            self.pending_scene_rewind_reset = true;
        }
        self.reseed_m3_alive_monsters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::replay_hud::{ReplayHudLayout, ReplayHudRenderer, ReplayHudState};

    #[test]
    fn m3_hidden_replay_hud_emits_zero_draws_and_ignores_pointer_events() {
        let mut state = ReplayHudState::new(3000);
        let renderer = ReplayHudRenderer::new();
        let stats = ReplayStatsSnapshot::default();
        assert!(!state.visible);
        assert!(renderer.draws(1280, 720, &state, &stats).is_empty());

        let layout = ReplayHudLayout::compute(1280, 720, true);
        let px = (layout.bar.x + 20) as f32;
        let py = (layout.bar.y + 20) as f32;
        assert_eq!(state.on_pointer_down(px, py, 1280, 720), (false, None));
        assert_eq!(state.on_pointer_move(px, py, 1280, 720), None);
    }
}
