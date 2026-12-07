use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use mandrake_common::FourCC;
use mandrake_sim::game_speed::{GameMode, GameSpeed};
use mandrake_tfl_sim::{TflSim, TflSimCheckpoint};
use tracing::info;

use crate::camera_control::MotionClock;
use crate::carnage_report::MapEnd;
use crate::clock::Instant;
use crate::object_history::FRACTION_ONE;
use crate::replay_hud::{
    KillFeedEntry, NORMAL_SPEED_INDEX, ReplayHudAction, ReplayStatsSnapshot, ReplayTheater,
    TeamArmyRow,
};
use crate::tfl_game::TflReplay;
use crate::tfl_map::TflMap;

use super::game_scene::{GameView, steps_on};
use super::input::ObmoCamera;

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
const MONS_SPELLING_OFFSET: usize = 0x138;
const MONS_FLAG_UNTRACKED: u32 = 0x800;
const MONSTER_FLAG_DEAD: u32 = 0x4000_0000;

#[derive(Clone, Debug)]
pub(super) struct TflAliveMonsterInfo {
    pub(super) name: String,
    pub(super) team: i16,
    pub(super) color: [u8; 3],
    pub(super) world_pos: [f32; 3],
}

#[derive(Default)]
pub(super) struct TflReplayTracker {
    pub(super) alive_monsters: HashMap<i16, TflAliveMonsterInfo>,
    pub(super) unit_names: HashMap<FourCC, String>,
}

pub(super) fn tfl_recording_total_ticks(map: &TflMap, sim: &TflSim) -> u32 {
    let last_cmd = sim.data.film.tick_commands.last().map_or(0, |tc| tc.tick);
    let header_end = map
        .film
        .as_ref()
        .map_or(sim.data.film.header.end_tick, |f| f.end_tick);
    header_end.max(last_cmd)
}

pub(super) fn new_tfl_replay_theater(
    map: &TflMap,
    sim: &TflSim,
) -> ReplayTheater<TflSimCheckpoint> {
    let mut theater = ReplayTheater::new(tfl_recording_total_ticks(map, sim));
    theater
        .checkpoints
        .capture_if_due(sim.tick, || sim.checkpoint());
    theater
}

fn tfl_team_color_rgb8(map: &TflMap, team_index: i16) -> [u8; 3] {
    if team_index < 0 {
        return ENEMY_TEAM_COLOR;
    }
    if let Some(film) = map.film.as_ref() {
        for p in &film.players {
            if p.team == team_index {
                let rgb = [
                    (p.primary[0] >> 8) as u8,
                    (p.primary[1] >> 8) as u8,
                    (p.primary[2] >> 8) as u8,
                ];
                if rgb != [0, 0, 0] {
                    return rgb;
                }
            }
        }
    }
    FALLBACK_TEAM_COLORS[(team_index as usize) % FALLBACK_TEAM_COLORS.len()]
}

fn tfl_team_display_label(map: &TflMap, team_index: i16) -> String {
    if team_index < 0 {
        return "Enemy".to_owned();
    }
    if let Some(film) = map.film.as_ref() {
        let mut team_players = film.players.iter().filter(|p| p.team == team_index);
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
        }
        if film.game_type == crate::tfl_hud::GAME_TYPE_SOLO && team_index != 0 {
            return "Enemy".to_owned();
        }
    }
    format!("Team {}", team_index + 1)
}

fn mons_is_untracked(sim: &TflSim, def: FourCC) -> bool {
    sim.statistics
        .definitions
        .iter()
        .find(|(tag, _)| *tag == def)
        .is_some_and(|(_, flags)| flags & MONS_FLAG_UNTRACKED != 0)
}

fn is_tracked_tfl_monster(sim: &TflSim, m: &mandrake_tfl_sim::monsters::TflMonster) -> bool {
    m.identifier != 0 && (m.flags & MONSTER_FLAG_DEAD) == 0 && !mons_is_untracked(sim, m.definition)
}

fn decode_mac_trimmed(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    mandrake_rec::mac_roman::decode(&bytes[..end])
        .trim()
        .to_owned()
}

fn resolve_tfl_monster_name(
    sim: &TflSim,
    cache: &mut HashMap<FourCC, String>,
    def: FourCC,
) -> String {
    if let Some(cached) = cache.get(&def) {
        return cached.clone();
    }
    let resolved = sim
        .data
        .peek_def(b"mons", def)
        .and_then(|d| d.tag(MONS_SPELLING_OFFSET))
        .and_then(|stli_id| {
            let raw = match sim.data.peek_def(b"stli", stli_id) {
                Some(s) => s.0.clone(),
                None => crate::tfl_map::tag_data(&sim.data.archive, b"stli", stli_id)?,
            };
            let list = crate::unit_info::string_list(&raw);
            let first = list.first()?;
            let text = decode_mac_trimmed(first);
            (!text.is_empty()).then_some(text)
        });
    let name = resolved.unwrap_or_else(|| def.as_str().trim().to_owned());
    cache.insert(def, name.clone());
    name
}

fn tfl_monster_world_pos(sim: &TflSim, m: &mandrake_tfl_sim::monsters::TflMonster) -> [f32; 3] {
    if let Some(o) = sim.objects.get(m.object) {
        [
            o.x as f32 / 1024.0,
            o.z as f32 / 1024.0,
            o.y as f32 / 1024.0,
        ]
    } else {
        [0.0, 0.0, 0.0]
    }
}

pub(super) fn build_tfl_stats_snapshot(map: &TflMap, sim: &TflSim) -> ReplayStatsSnapshot {
    let mut live_by_team: BTreeMap<i16, u32> = BTreeMap::new();
    for m in &sim.monsters {
        if is_tracked_tfl_monster(sim, m) {
            *live_by_team.entry(m.team).or_insert(0) += 1;
        }
    }

    let player_teams: HashMap<i16, i16> = sim
        .statistics_teams()
        .ok()
        .map(|teams| {
            teams
                .player_teams
                .into_iter()
                .enumerate()
                .map(|(slot, team)| (slot as i16, team))
                .collect()
        })
        .unwrap_or_else(|| {
            map.film
                .as_ref()
                .map(|f| f.players.iter().map(|p| (p.slot as i16, p.team)).collect())
                .unwrap_or_default()
        });

    let mut damage_taken_by_team: BTreeMap<i16, i32> = BTreeMap::new();
    let mut unit_agg_by_team: BTreeMap<i16, (u32, u32, u32, i32)> = BTreeMap::new();
    for (entry, rec) in sim.statistics.palette.iter().zip(&sim.statistics.units) {
        if mons_is_untracked(sim, entry.mons) {
            continue;
        }
        let team = if entry.player >= 0 {
            player_teams.get(&entry.player).copied().unwrap_or(-1)
        } else {
            -1
        };
        let dmg_taken = rec.hit_points_and_damage.saturating_sub(rec.hit_points);
        let taken = damage_taken_by_team.entry(team).or_insert(0);
        *taken = taken.wrapping_add(dmg_taken);

        let agg = unit_agg_by_team.entry(team).or_insert((0, 0, 0, 0));
        let fielded = rec.fielded.max(0) as u32;
        let alive = rec.alive.max(0) as u32;
        agg.0 += fielded;
        agg.1 += fielded.saturating_sub(alive);
        agg.2 += rec.kills.max(0) as u32;
        agg.3 = agg.3.wrapping_add(rec.damage);
    }

    let mut rows = Vec::new();
    let mut seen_teams = HashSet::new();

    for t in &sim.statistics.teams {
        let live = live_by_team.get(&t.team).copied().unwrap_or(0);
        let (agg_total, agg_losses, agg_kills, agg_dmg_dealt) = unit_agg_by_team
            .get(&t.team)
            .copied()
            .unwrap_or((0, 0, 0, 0));
        let losses = (t.losses.max(0) as u32).max(agg_losses);
        let stat_total = (t.survivors.max(0) as u32 + losses).max(agg_total);
        let total_units = (live + losses).max(stat_total);
        let kills = (t.kills.max(0) as u32).max(agg_kills);
        let dmg_dealt_raw = if t.damage != 0 {
            t.damage
        } else {
            agg_dmg_dealt
        };
        if total_units == 0 && kills == 0 && losses == 0 {
            continue;
        }
        seen_teams.insert(t.team);
        let dmg_taken = damage_taken_by_team.get(&t.team).copied().unwrap_or(0);
        rows.push(TeamArmyRow {
            team_index: t.team,
            team_name: tfl_team_display_label(map, t.team),
            color: tfl_team_color_rgb8(map, t.team),
            alive_units: live,
            total_units,
            kills,
            losses,
            damage_dealt: mandrake_sim::statistics::format_damage(dmg_dealt_raw).max(0) as u32,
            damage_taken: mandrake_sim::statistics::format_damage(dmg_taken).max(0) as u32,
        });
    }

    let mut extra_teams: BTreeMap<i16, ()> = BTreeMap::new();
    for &team in live_by_team.keys() {
        if !seen_teams.contains(&team) {
            extra_teams.insert(team, ());
        }
    }
    for &team in unit_agg_by_team.keys() {
        if !seen_teams.contains(&team) {
            extra_teams.insert(team, ());
        }
    }

    for team in extra_teams.into_keys() {
        let live = live_by_team.get(&team).copied().unwrap_or(0);
        let (stat_total, losses, kills, dmg_dealt) =
            unit_agg_by_team.get(&team).copied().unwrap_or((0, 0, 0, 0));
        let total_units = (live + losses).max(stat_total);
        if total_units == 0 && kills == 0 && losses == 0 {
            continue;
        }
        if team < 0 && live == 0 && losses == 0 && kills == 0 {
            continue;
        }
        let dmg_taken = damage_taken_by_team.get(&team).copied().unwrap_or(0);
        rows.push(TeamArmyRow {
            team_index: team,
            team_name: tfl_team_display_label(map, team),
            color: tfl_team_color_rgb8(map, team),
            alive_units: live,
            total_units,
            kills,
            losses,
            damage_dealt: mandrake_sim::statistics::format_damage(dmg_dealt).max(0) as u32,
            damage_taken: mandrake_sim::statistics::format_damage(dmg_taken).max(0) as u32,
        });
    }

    ReplayStatsSnapshot {
        current_tick: sim.tick,
        teams: rows,
    }
}

impl GameView {
    pub(super) fn replay_theater_visible(&self) -> bool {
        self.live.is_none()
            && self
                .replay_theater
                .as_ref()
                .is_some_and(|t| t.state.visible)
    }

    pub(super) fn is_replay_seeking(&self) -> bool {
        self.live.is_none()
            && self
                .replay_theater
                .as_ref()
                .is_some_and(|t| t.pending_seek_target.is_some())
    }

    pub(super) fn sync_replay_theater_playback(&mut self) {
        if self.live.is_some() {
            return;
        }
        let tick = self.replay.as_ref().map_or(0, TflReplay::tick);
        let paused = self.paused || self.speed.index() == 0;
        let speed_index = self.speed.index();
        if let Some(theater) = self.replay_theater.as_mut() {
            theater.sync_playback(tick, paused, speed_index);
        }
    }

    pub(super) fn toggle_replay_hud(&mut self) {
        if self.live.is_some() {
            return;
        }
        let Some(theater) = self.replay_theater.as_mut() else {
            return;
        };
        theater.state.toggle_visible();
        let visible = theater.state.visible;
        info!(
            "TFL film theater HUD {}",
            if visible { "shown" } else { "hidden" }
        );
        if visible {
            self.sync_replay_theater_playback();
            if self
                .replay_theater
                .as_ref()
                .is_some_and(|t| t.state.stats_open)
                && let Some(sim) = self.replay.as_ref().and_then(TflReplay::sim)
            {
                let snapshot = build_tfl_stats_snapshot(&self.map, sim);
                if let Some(theater) = self.replay_theater.as_mut() {
                    theater.stats = snapshot;
                }
            }
        }
    }

    pub(super) fn handle_replay_hud_action(&mut self, action: ReplayHudAction) {
        if self.live.is_some() || self.replay_theater.is_none() {
            return;
        }
        match action {
            ReplayHudAction::TogglePause => {
                let currently_paused = self.paused || self.speed.index() == 0;
                if currently_paused {
                    self.paused = false;
                    if self.speed.index() == 0 {
                        self.speed.set_film_index(NORMAL_SPEED_INDEX);
                    }
                } else {
                    self.paused = true;
                }
                crate::crash_report::set_pause_and_speed(
                    self.paused,
                    Some(f32::from(self.speed.speed()) / 256.0),
                );
                self.sync_replay_theater_playback();
            }
            ReplayHudAction::SetSpeedIndex(idx) => {
                self.speed.set_film_index(idx);
                crate::crash_report::set_pause_and_speed(
                    self.paused,
                    Some(f32::from(self.speed.speed()) / 256.0),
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
                    && let Some(sim) = self.replay.as_ref().and_then(TflReplay::sim)
                {
                    let snapshot = build_tfl_stats_snapshot(&self.map, sim);
                    if let Some(theater) = self.replay_theater.as_mut() {
                        theater.stats = snapshot;
                    }
                }
            }
            ReplayHudAction::Hide => {}
        }
    }

    pub(super) fn sync_replay_theater_for_render(&mut self) {
        if self.live.is_some() {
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
        let cur_tick = self.replay.as_ref().map_or(0, TflReplay::tick);
        if stats_open
            && (stats_tick != cur_tick || stats_empty)
            && let Some(sim) = self.replay.as_ref().and_then(TflReplay::sim)
        {
            let snapshot = build_tfl_stats_snapshot(&self.map, sim);
            if let Some(theater) = self.replay_theater.as_mut() {
                theater.stats = snapshot;
            }
        }
    }

    pub(super) fn maybe_capture_tfl_checkpoint(&mut self) {
        if self.live.is_some() || self.replay_theater.is_none() {
            return;
        }
        let Some(tick) = self.replay.as_ref().map(TflReplay::tick) else {
            return;
        };
        let should_capture = self
            .replay_theater
            .as_ref()
            .is_some_and(|t| t.checkpoints.should_capture(tick));
        if should_capture
            && let Some(cp) = self.replay.as_ref().and_then(TflReplay::checkpoint)
            && let Some(theater) = self.replay_theater.as_mut()
        {
            theater.checkpoints.insert(tick, cp);
        }
        self.sync_replay_theater_playback();
    }

    fn snapshot_tfl_alive_monsters(&mut self) -> HashMap<i16, TflAliveMonsterInfo> {
        let Some(sim) = self.replay.as_ref().and_then(TflReplay::sim) else {
            return HashMap::new();
        };
        let mut out = HashMap::new();
        for m in &sim.monsters {
            if !is_tracked_tfl_monster(sim, m) {
                continue;
            }
            let name =
                resolve_tfl_monster_name(sim, &mut self.replay_tracker.unit_names, m.definition);
            let color = tfl_team_color_rgb8(&self.map, m.team);
            let world_pos = tfl_monster_world_pos(sim, m);
            out.insert(
                m.identifier,
                TflAliveMonsterInfo {
                    name,
                    team: m.team,
                    color,
                    world_pos,
                },
            );
        }
        out
    }

    pub(super) fn reseed_tfl_alive_monsters(&mut self) {
        if self.live.is_some() || self.replay_theater.is_none() {
            return;
        }
        self.replay_tracker.alive_monsters = self.snapshot_tfl_alive_monsters();
    }

    pub(super) fn record_tfl_kills(&mut self) {
        if self.live.is_some() || self.replay_theater.is_none() {
            return;
        }
        let curr_alive = self.snapshot_tfl_alive_monsters();
        let prev_alive = std::mem::replace(&mut self.replay_tracker.alive_monsters, curr_alive);
        let curr_alive = &self.replay_tracker.alive_monsters;
        let current_tick = self.replay.as_ref().map_or(0, TflReplay::tick);

        let mut disappeared: Vec<(i16, &TflAliveMonsterInfo)> = prev_alive
            .iter()
            .filter(|&(&id, _)| !curr_alive.contains_key(&id))
            .map(|(&id, info)| (id, info))
            .collect();
        disappeared.sort_unstable_by_key(|&(id, _)| id);

        if let Some(theater) = self.replay_theater.as_mut() {
            for (victim_id, info) in disappeared {
                theater.kill_feed.record(KillFeedEntry {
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
        }
    }

    pub(super) fn step_replay_seek(&mut self, budget: Duration) -> bool {
        if self.live.is_some() {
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
        let Some(current_tick) = self.replay.as_ref().map(TflReplay::tick) else {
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
            if let Some(sound) = self.film_sound.as_mut() {
                sound.stop();
            }
            if let Some(replay) = self.replay.as_mut() {
                replay.restore_checkpoint(&cp);
            }
            self.resync_after_jump(rewound);
            jumped = true;
        }

        let mut stepped: u32 = 0;
        loop {
            let cur = self.replay.as_ref().map_or(target_tick, TflReplay::tick);
            if cur >= target_tick || !steps_on(self.replay.as_ref(), self.film_end) {
                break;
            }
            if stepped > 0 && started.elapsed() >= budget {
                break;
            }
            let ok = self.replay.as_mut().is_some_and(TflReplay::step);
            if !ok {
                break;
            }
            if let Some(replay) = self.replay.as_mut() {
                let _ = replay.take_sound_events();
                if let Some(sim) = replay.sim_mut() {
                    let _ = sim.take_interest_events();
                    let _ = sim.take_camera_movements();
                    let _ = crate::tfl_net::interface_news(sim);
                }
            }
            self.record_tfl_kills();
            self.maybe_capture_tfl_checkpoint();
            stepped += 1;
        }

        if jumped || stepped > 0 {
            self.world = self.world.wrapping_add(1);
            if let (Some(film), Some(sim)) = (
                self.film_ui.as_mut(),
                self.replay.as_ref().and_then(TflReplay::sim),
            ) {
                film.selection.forget_removed(sim);
                if let Some(hud) = self.hud.as_mut() {
                    hud.update_selection(
                        sim,
                        &film.selection.selected,
                        crate::tfl_hud_selection::Viewer::FILM,
                    );
                }
            }
            if let Some(hud) = self.hud.as_mut()
                && let Some(r) = self.replay.as_ref()
                && let Some(sim) = r.sim()
            {
                let view = crate::world_view::tfl::interface_view(sim, r.tick());
                hud.update_owned(view);
                hud.update_scores(sim);
            }
        }

        let cur = self.replay.as_ref().map_or(target_tick, TflReplay::tick);
        let done = cur >= target_tick
            || !steps_on(self.replay.as_ref(), self.film_end)
            || self.replay.as_ref().is_some_and(|r| r.stop().is_some());

        if done {
            if let Some(theater) = self.replay_theater.as_mut() {
                theater.clear_seek();
            }
            self.reset_speed_buffer();
            if self
                .replay_theater
                .as_ref()
                .is_some_and(|t| t.state.stats_open)
                && let Some(sim) = self.replay.as_ref().and_then(TflReplay::sim)
            {
                let snapshot = build_tfl_stats_snapshot(&self.map, sim);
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

    fn reset_speed_buffer(&mut self) {
        let idx = self.speed.index();
        self.speed = GameSpeed::new(GameMode::Film, false, idx);
        if let Some(hud) = self.hud.as_mut() {
            hud.clear_speed_popup();
        }
    }

    fn resync_after_jump(&mut self, rewound: bool) {
        self.end = MapEnd::new(false);
        self.end_announced = false;
        self.motion = MotionClock::default();
        self.motion_tick = None;
        self.fraction = FRACTION_ONE;
        self.obmo = ObmoCamera::default();
        if let Some(scene) = self.scene.as_mut() {
            scene.reset_for_jump(&self.map, rewound);
        }
        self.reset_speed_buffer();
        self.reseed_tfl_alive_monsters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay_hud::{ReplayHudLayout, ReplayHudRenderer, ReplayHudState};

    #[test]
    fn tfl_hidden_replay_hud_emits_zero_draws_and_ignores_pointer_events() {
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
