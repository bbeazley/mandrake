use crate::app::ClientApp;
use crate::carnage_report::MapEnd;
use crate::clock::Instant;
use crate::effects::{load_local_projectiles, load_particle_field};
use crate::game_speed::{GameMode, GameSpeed};
use crate::media;
use crate::move_marker::LocalSprites;
use crate::replay_hud::{
    KillFeedEntry, NORMAL_SPEED_INDEX, ReplayHudAction, ReplayStatsSnapshot, ReplayTheater,
    TeamArmyRow,
};
use crate::scenery_billboards::refresh_static_scenery;
use crate::unit_anim::{EngineIdleModel, UnitAnimator, unit_motions};
use mandrake_common::FourCC;
use mandrake_rec::Recording;
use mandrake_sim::{CombatEvent, Simulation, SimulationCheckpoint};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;
use tracing::info;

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

#[derive(Clone, Debug)]
pub(crate) struct AliveMonsterInfo {
    pub(crate) name: String,
    pub(crate) team: i16,
    pub(crate) color: [u8; 3],
    pub(crate) world_pos: [f32; 3],
}

#[derive(Clone, Debug)]
pub(crate) struct MapEndInit {
    pub(crate) alternative_next_level: bool,
    pub(crate) tag_files: Option<(PathBuf, Vec<String>, Option<String>)>,
}

impl MapEndInit {
    pub(crate) fn build(&self) -> MapEnd {
        let mut end = MapEnd::new(self.alternative_next_level);
        if let Some((dir, plugins, metaserver)) = &self.tag_files {
            end = end.with_tag_files(dir.clone(), plugins.clone(), metaserver.clone());
        }
        end
    }
}

#[derive(Default)]
pub(crate) struct ReplayTracker {
    pub(crate) alive_monsters: HashMap<u32, AliveMonsterInfo>,
    pub(crate) unit_names: HashMap<FourCC, String>,
    pub(crate) map_end_init: Option<MapEndInit>,
}

pub(crate) fn recording_total_ticks(rec: &Recording) -> u32 {
    let last_cmd = rec.tick_commands.last().map_or(0, |tc| tc.tick);
    rec.header.end_tick.max(last_cmd)
}

pub(crate) fn new_replay_theater(
    rec: &Recording,
    sim: &Simulation,
) -> ReplayTheater<SimulationCheckpoint> {
    let mut theater = ReplayTheater::new(recording_total_ticks(rec));
    theater
        .checkpoints
        .capture_if_due(sim.current_tick, || sim.checkpoint());
    theater
}

fn team_color_rgb8(players: &mandrake_sim::players::Players, team_index: i16) -> [u8; 3] {
    if team_index < 0 {
        return ENEMY_TEAM_COLOR;
    }
    if let Some(team) = players.teams.get(team_index as usize)
        && let Ok(captain) = usize::try_from(team.player)
        && let Some(colors) = players.colors.get(captain)
    {
        let c = colors[0];
        let rgb = [(c[0] >> 8) as u8, (c[1] >> 8) as u8, (c[2] >> 8) as u8];
        if rgb != [0, 0, 0] {
            return rgb;
        }
    }
    FALLBACK_TEAM_COLORS[(team_index as usize) % FALLBACK_TEAM_COLORS.len()]
}

fn decode_mac_trimmed(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    mandrake_rec::mac_roman::decode(&bytes[..end])
        .trim()
        .to_string()
}

fn team_display_label(
    players: &mandrake_sim::players::Players,
    film_names: &[(mandrake_session::Text, mandrake_session::Text)],
    team_index: i16,
) -> String {
    if team_index < 0 {
        return "Enemy".to_string();
    }
    if let Some(team) = players.teams.get(team_index as usize)
        && let Ok(captain) = usize::try_from(team.player)
    {
        if let Some((player_name, team_name)) = film_names.get(captain) {
            let raw = if team.players != 1 {
                &team_name.0
            } else {
                &player_name.0
            };
            let decoded = decode_mac_trimmed(raw);
            if !decoded.is_empty() {
                return decoded;
            }
        }
        if let Some(raw) = players.names.get(captain) {
            let decoded = decode_mac_trimmed(raw);
            if !decoded.is_empty() {
                return decoded;
            }
        }
        if players
            .players
            .get(captain)
            .is_some_and(|cap| cap.field_09 != 0)
        {
            return "Enemy".to_string();
        }
    }
    format!("Team {}", team_index + 1)
}

fn is_tracked_alive_monster(m: &mandrake_sim::engine_rng::EngineMonster) -> bool {
    m.identifier != 0 && m.mode != 13 && m.ambient.is_none()
}

fn monster_world_pos(sim: &Simulation, unit_id: u32, fallback_xy: (i32, i32)) -> [f32; 3] {
    if let Some(u) = sim.units.get(&unit_id) {
        [
            u.position.x.to_f32(),
            u.position.y.to_f32(),
            u.position.z.to_f32(),
        ]
    } else {
        [
            fallback_xy.0 as f32 / 512.0,
            0.0,
            fallback_xy.1 as f32 / 512.0,
        ]
    }
}

pub(crate) fn build_stats_snapshot(
    sim: &Simulation,
    film_names: &[(mandrake_session::Text, mandrake_session::Text)],
) -> ReplayStatsSnapshot {
    let world = &sim.engine;
    let players = &world.players;

    let mut live_by_team: BTreeMap<i16, u32> = BTreeMap::new();
    for m in &world.monsters {
        if is_tracked_alive_monster(m) {
            *live_by_team.entry(m.team).or_insert(0) += 1;
        }
    }

    let mut rows = Vec::new();
    let mut seen_teams = HashSet::new();

    if let Some(view) = sim.statistics() {
        for t in &view.statistics.team_rankings {
            let Some(team) = usize::try_from(t.team)
                .ok()
                .and_then(|i| players.teams.get(i))
            else {
                continue;
            };
            let Some(captain) = usize::try_from(team.player).ok() else {
                continue;
            };
            let Some(cap) = players.players.get(captain) else {
                continue;
            };
            if team.players == 0 || cap.flags & 4 != 0 {
                continue;
            }
            let live = live_by_team.get(&t.team).copied().unwrap_or(0);
            let losses = t.losses.max(0) as u32;
            let stat_total = t.survivors.max(0) as u32 + losses;
            let total_units = (live + losses).max(stat_total);
            let kills = t.kills.max(0) as u32;
            if total_units == 0 && kills == 0 && losses == 0 {
                continue;
            }
            seen_teams.insert(t.team);
            rows.push(TeamArmyRow {
                team_index: t.team,
                team_name: team_display_label(players, film_names, t.team),
                color: team_color_rgb8(players, t.team),
                alive_units: live,
                total_units,
                kills,
                losses,
                damage_dealt: mandrake_sim::statistics::format_damage(t.damage_dealt).max(0) as u32,
                damage_taken: mandrake_sim::statistics::format_damage(t.damage_taken).max(0) as u32,
            });
        }
    }

    // Aggregate statistics.units for teams not yet represented in team_rankings
    // (for instance at tick 0 before the first ranking pass, or solo-campaign enemy armies).
    let mut extra_units: BTreeMap<i16, (u32, u32, u32, i32, i32)> = BTreeMap::new();
    for u in world.statistics.units.iter().filter(|u| !u.deleted) {
        if u.costs
            .is_some_and(|c| c.flags & 0x800 != 0 || matches!(c.class, 5 | 6))
        {
            continue;
        }
        let team_idx = usize::try_from(u.owner)
            .ok()
            .and_then(|o| players.players.get(o))
            .map_or(-1i16, |p| i16::from(p.field_0b));
        if seen_teams.contains(&team_idx) {
            continue;
        }
        let entry = extra_units.entry(team_idx).or_insert((0, 0, 0, 0, 0));
        let total = u.totals.total.max(0) as u32;
        let alive = u.totals.alive.max(0) as u32;
        entry.0 += total;
        entry.1 += total.saturating_sub(alive);
        entry.2 += u.totals.kills.max(0) as u32;
        entry.3 = entry.3.wrapping_add(u.totals.damage_dealt);
        entry.4 = entry.4.wrapping_add(u.totals.damage_taken);
    }

    let mut extra_teams: BTreeMap<i16, ()> = BTreeMap::new();
    for &team_idx in live_by_team.keys() {
        if !seen_teams.contains(&team_idx) {
            extra_teams.insert(team_idx, ());
        }
    }
    for &team_idx in extra_units.keys() {
        if !seen_teams.contains(&team_idx) {
            extra_teams.insert(team_idx, ());
        }
    }

    for team_idx in extra_teams.into_keys() {
        let live = live_by_team.get(&team_idx).copied().unwrap_or(0);
        if team_idx < 0 && live == 0 {
            continue;
        }
        let (stat_total, losses, kills, dmg_dealt, dmg_taken) = extra_units
            .get(&team_idx)
            .copied()
            .unwrap_or((0, 0, 0, 0, 0));
        let total_units = (live + losses).max(stat_total);
        if total_units == 0 && kills == 0 && losses == 0 {
            continue;
        }
        rows.push(TeamArmyRow {
            team_index: team_idx,
            team_name: team_display_label(players, film_names, team_idx),
            color: team_color_rgb8(players, team_idx),
            alive_units: live,
            total_units,
            kills,
            losses,
            damage_dealt: mandrake_sim::statistics::format_damage(dmg_dealt).max(0) as u32,
            damage_taken: mandrake_sim::statistics::format_damage(dmg_taken).max(0) as u32,
        });
    }

    ReplayStatsSnapshot {
        current_tick: sim.current_tick,
        teams: rows,
    }
}

impl ClientApp {
    pub(crate) fn replay_theater_visible(&self) -> bool {
        self.replay_theater
            .as_ref()
            .is_some_and(|t| t.state.visible)
    }

    pub(crate) fn is_replay_seeking(&self) -> bool {
        self.replay_theater
            .as_ref()
            .is_some_and(|t| t.pending_seek_target.is_some())
    }

    pub(crate) fn sync_replay_theater_playback(&mut self) {
        let tick = self.sim.current_tick;
        let paused = self.sim_paused || self.game_speed.index() == 0;
        let speed_index = self.game_speed.index();
        if let Some(theater) = self.replay_theater.as_mut() {
            theater.sync_playback(tick, paused, speed_index);
        }
    }

    pub(crate) fn toggle_replay_hud(&mut self) {
        let Some(theater) = self.replay_theater.as_mut() else {
            return;
        };
        theater.state.toggle_visible();
        let visible = theater.state.visible;
        info!(
            "Film theater HUD {}",
            if visible { "shown" } else { "hidden" }
        );
        if visible {
            self.sync_replay_theater_playback();
            if self
                .replay_theater
                .as_ref()
                .is_some_and(|t| t.state.stats_open)
            {
                let snapshot = build_stats_snapshot(&self.sim, &self.film_names);
                if let Some(theater) = self.replay_theater.as_mut() {
                    theater.stats = snapshot;
                }
            }
        }
    }

    pub(crate) fn handle_replay_hud_action(&mut self, action: ReplayHudAction) {
        match action {
            ReplayHudAction::TogglePause => {
                let currently_paused = self.sim_paused || self.game_speed.index() == 0;
                if currently_paused {
                    self.sim_paused = false;
                    if self.game_speed.index() == 0 {
                        self.game_speed.set_film_index(NORMAL_SPEED_INDEX);
                    }
                } else {
                    self.sim_paused = true;
                }
                crate::crash_report::set_pause_and_speed(
                    self.sim_paused,
                    Some(f32::from(self.game_speed.speed()) / 256.0),
                );
                self.sync_replay_theater_playback();
            }
            ReplayHudAction::SetSpeedIndex(idx) => {
                self.game_speed.set_film_index(idx);
                crate::crash_report::set_pause_and_speed(
                    self.sim_paused,
                    Some(f32::from(self.game_speed.speed()) / 256.0),
                );
                self.sync_replay_theater_playback();
            }
            ReplayHudAction::SeekToTick(target) => {
                if let Some(theater) = self.replay_theater.as_mut() {
                    theater.request_seek(target);
                }
            }
            ReplayHudAction::ToggleStatsPanel => {
                // ReplayHudState::on_pointer_down already toggled stats_open.
                if self
                    .replay_theater
                    .as_ref()
                    .is_some_and(|t| t.state.stats_open)
                {
                    let snapshot = build_stats_snapshot(&self.sim, &self.film_names);
                    if let Some(theater) = self.replay_theater.as_mut() {
                        theater.stats = snapshot;
                    }
                }
            }
            ReplayHudAction::Hide => {}
        }
    }

    pub(crate) fn sync_replay_theater_for_render(&mut self) {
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
        if stats_open && (stats_tick != self.sim.current_tick || stats_empty) {
            let snapshot = build_stats_snapshot(&self.sim, &self.film_names);
            if let Some(theater) = self.replay_theater.as_mut() {
                theater.stats = snapshot;
            }
        }
    }

    pub(crate) fn maybe_capture_replay_checkpoint(&mut self) {
        if self.replay_theater.is_none() {
            return;
        }
        let tick = self.sim.current_tick;
        let should_capture = self
            .replay_theater
            .as_ref()
            .is_some_and(|t| t.checkpoints.should_capture(tick));
        if should_capture {
            let cp = self.sim.checkpoint();
            if let Some(theater) = self.replay_theater.as_mut() {
                theater.checkpoints.insert(tick, cp);
            }
        }
        self.sync_replay_theater_playback();
    }

    fn resolve_monster_name(&mut self, def_tag: FourCC) -> String {
        if let Some(cached) = self.replay_tracker.unit_names.get(&def_tag) {
            return cached.clone();
        }
        let mut resolved = None;
        if let Some(mons) = crate::map_load::find_tag_data(
            &self.archive,
            self.large_archive.as_ref(),
            *b"mons",
            def_tag,
            false,
        ) && let Some(stli_bytes) = mons.get(0x1a8..0x1ac)
        {
            let stli_id = FourCC([stli_bytes[0], stli_bytes[1], stli_bytes[2], stli_bytes[3]]);
            let raw_stli = crate::map_load::find_tag_data(
                &self.archive,
                self.large_archive.as_ref(),
                *b"stli",
                stli_id,
                false,
            )
            .or_else(|| {
                self.hud
                    .as_ref()
                    .and_then(|h| h.tags_lookup().get(FourCC(*b"stli"), stli_id))
            });
            if let Some(raw_stli) = raw_stli {
                let list = crate::unit_info::string_list(&raw_stli);
                if let Some(first) = list.first() {
                    let text = decode_mac_trimmed(first);
                    if !text.is_empty() {
                        resolved = Some(text);
                    }
                }
            }
        }
        let name = resolved.unwrap_or_else(|| def_tag.as_str().trim().to_string());
        self.replay_tracker.unit_names.insert(def_tag, name.clone());
        name
    }

    fn snapshot_alive_monsters(&mut self) -> HashMap<u32, AliveMonsterInfo> {
        let mut entries: Vec<(u32, FourCC, i16, [f32; 3])> = Vec::new();
        for m in &self.sim.engine.monsters {
            if !is_tracked_alive_monster(m) {
                continue;
            }
            let Some(unit_id) = m.unit_key() else {
                continue;
            };
            let Some(def) = self.sim.engine.monster_definitions.get(m.definition) else {
                continue;
            };
            let pos = monster_world_pos(&self.sim, unit_id, m.position);
            entries.push((unit_id, def.tag, m.team, pos));
        }
        let mut out = HashMap::with_capacity(entries.len());
        for (unit_id, def_tag, team, world_pos) in entries {
            let name = self.resolve_monster_name(def_tag);
            let color = team_color_rgb8(&self.sim.engine.players, team);
            out.insert(
                unit_id,
                AliveMonsterInfo {
                    name,
                    team,
                    color,
                    world_pos,
                },
            );
        }
        out
    }

    pub(crate) fn reseed_replay_alive_monsters(&mut self) {
        if self.replay_theater.is_none() {
            return;
        }
        self.replay_tracker.alive_monsters = self.snapshot_alive_monsters();
    }

    pub(crate) fn record_replay_kills(&mut self, events: &[CombatEvent]) {
        if self.replay_theater.is_none() {
            return;
        }
        let curr_alive = self.snapshot_alive_monsters();
        let prev_alive = std::mem::replace(&mut self.replay_tracker.alive_monsters, curr_alive);
        let curr_alive = &self.replay_tracker.alive_monsters;
        let current_tick = self.sim.current_tick;
        let renamed_old: HashSet<u32> = self
            .unit_animator
            .renamed()
            .iter()
            .map(|&(old, _)| old)
            .collect();

        let mut recorded_victims: HashSet<u32> = HashSet::new();
        let mut new_entries: Vec<KillFeedEntry> = Vec::new();

        for event in events {
            let CombatEvent::UnitKilled {
                tick,
                unit_id,
                killer,
                ..
            } = *event
            else {
                continue;
            };
            recorded_victims.insert(unit_id);
            let Some(victim_info) = prev_alive
                .get(&unit_id)
                .or_else(|| curr_alive.get(&unit_id))
            else {
                // Skip untracked ambient wildlife kills so the kill feed tracks combat units.
                continue;
            };
            let (victim_name, victim_team, victim_color, world_pos) = (
                victim_info.name.clone(),
                victim_info.team,
                victim_info.color,
                Some(victim_info.world_pos),
            );
            let killer_info = (killer != 0 && killer != unit_id)
                .then(|| prev_alive.get(&killer).or_else(|| curr_alive.get(&killer)))
                .flatten();
            let (killer_name, killer_team, killer_color) = match killer_info {
                Some(info) => (Some(info.name.clone()), Some(info.team), Some(info.color)),
                None => (None, None, None),
            };
            new_entries.push(KillFeedEntry {
                tick,
                victim_id: unit_id,
                victim_name,
                victim_team,
                victim_color,
                killer_name,
                killer_team,
                killer_color,
                world_pos,
            });
        }

        // Catch kills from map actions, falling, drowning, or script deletions that do not emit CombatEvent::UnitKilled.
        let mut disappeared: Vec<(u32, &AliveMonsterInfo)> = prev_alive
            .iter()
            .filter(|&(&id, _)| {
                !curr_alive.contains_key(&id)
                    && !renamed_old.contains(&id)
                    && !recorded_victims.contains(&id)
            })
            .map(|(&id, info)| (id, info))
            .collect();
        disappeared.sort_unstable_by_key(|&(id, _)| id);

        for (victim_id, info) in disappeared {
            new_entries.push(KillFeedEntry {
                tick: current_tick,
                victim_id,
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

    pub(crate) fn step_replay_seek(&mut self, budget: Duration) -> bool {
        let Some(target_tick) = self
            .replay_theater
            .as_ref()
            .and_then(|t| t.pending_seek_target)
        else {
            return true;
        };
        let started = Instant::now();
        let current_tick = self.sim.current_tick;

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
            self.sim.restore_checkpoint(&cp);
            self.resync_client_after_jump(rewound);
            jumped = true;
        }

        let audio = self.audio.take();
        let mut stepped: i32 = 0;
        let stopped = |sim: &Simulation| sim.ticks_stopped() || sim.engine_stop.is_some();

        while self.sim.current_tick < target_tick {
            if stopped(&self.sim) {
                break;
            }
            if stepped > 0 && started.elapsed() >= budget {
                break;
            }
            self.game_tick();
            stepped += 1;
        }

        if stepped > 0 {
            self.after_ticks(stepped);
            if let Some(local) = self.local_projectiles.as_mut() {
                let _ = local.take_sounds();
            }
        }

        self.audio = audio;
        self.pending_animation_sounds.clear();

        let done = self.sim.current_tick >= target_tick || stopped(&self.sim);
        if done {
            if let Some(theater) = self.replay_theater.as_mut() {
                theater.clear_seek();
            }
            self.reset_game_speed_buffer();
            if jumped || stepped > 0 {
                self.hud_selection = None;
                self.selected_unit_ids
                    .retain(|id| self.sim.units.get(id).is_some_and(|u| u.is_alive()));
                if let Some(mm) = self.minimap.as_mut() {
                    mm.map.redraw();
                }
            }
            if self
                .replay_theater
                .as_ref()
                .is_some_and(|t| t.state.stats_open)
            {
                let snapshot = build_stats_snapshot(&self.sim, &self.film_names);
                if let Some(theater) = self.replay_theater.as_mut() {
                    theater.stats = snapshot;
                }
            }
        }
        self.sync_replay_theater_playback();
        done
    }

    pub(crate) fn step_replay_seek_budgeted(&mut self) -> bool {
        self.step_replay_seek(SEEK_FRAME_BUDGET)
    }

    fn reset_game_speed_buffer(&mut self) {
        let idx = self.game_speed.index();
        self.game_speed = GameSpeed::new(GameMode::Film, false, idx);
        if let Some(hud) = self.hud.as_mut() {
            hud.clear_speed_popup();
        }
    }

    fn resync_client_after_jump(&mut self, rewound: bool) {
        self.pending_animation_sounds.clear();
        self.local_sprites = LocalSprites::new();
        self.hud_selection = None;
        self.selected_unit_ids
            .retain(|id| self.sim.units.get(id).is_some_and(|u| u.is_alive()));
        self.walking_orders.clear();
        self.stop_line_key = None;
        self.map_over = None;
        if let Some(init) = &self.replay_tracker.map_end_init {
            self.map_end = Some(init.build());
        } else if let Some(end) = self.map_end.as_mut() {
            end.update(
                crate::carnage_report::EndStage::Playing,
                self.machine_clock.elapsed().as_secs_f64(),
            );
        }

        let observer = self
            .camera_control
            .observer(&self.observer, self.camera_frame())
            .location()
            .point;
        self.particle_field = load_particle_field(
            &self.archive,
            self.large_archive.as_ref(),
            &self.mesh_tag,
            &self.sim,
            observer,
        );
        self.local_projectiles = load_local_projectiles(
            &self.archive,
            self.large_archive.as_ref(),
            &self.sim,
            &self.mesh_tag,
        );

        let engine_idle = EngineIdleModel::new(&self.sim);
        let mut animator = UnitAnimator::with_engine_idle(engine_idle);
        animator.seed_motions(unit_motions(&self.sim, animator.engine_model()));
        self.unit_animator = animator;

        if rewound {
            self.landscape_edits.clear();
            self.fire_state = crate::fire_fx::FireFxState::default();
        }

        if let Some(gpu) = self.gpu_state.as_mut() {
            let rig = &mut gpu.rig;
            if rewound {
                rig.reset_landscape_for_rewind(
                    self.terrain_texture.as_ref(),
                    self.water.as_ref(),
                    &self.mesh_tag,
                );
            } else {
                rig.invalidate_dynamic_caches_after_jump();
            }
            rig.sync_models_and_terrain_after_tick(
                &self.mesh_tag,
                &self.sim,
                &self.archive,
                self.large_archive.as_ref(),
                self.landscape_detail.as_deref(),
                true,
                true,
            );
            let _ = rig
                .sprite_mgr
                .scenery_objects
                .follow(crate::world_view::myth2::scenery_view(&self.sim.engine));
            refresh_static_scenery(
                rig,
                &self.mesh_tag,
                &self.connectors,
                &self.sim,
                media::local_time(self.sim.current_tick),
                self.render_camera.eye_position(),
            );
        }

        if let Some(mm) = self.minimap.as_mut() {
            mm.before_tick(
                self.sim.current_tick,
                crate::world_view::myth2::minimap_view(&self.sim).as_ref(),
            );
            mm.map.redraw();
        }

        self.reset_game_speed_buffer();
        self.reseed_replay_alive_monsters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay_hud::{ReplayHudLayout, ReplayHudRenderer, ReplayHudState};
    use mandrake_rec::header::RecordingHeader;
    use mandrake_rec::{CommandPacket, TickCommands};

    #[test]
    fn recording_total_ticks_prefers_max_of_header_and_last_command() {
        let mut header = RecordingHeader {
            name: "test".to_string(),
            tag_type: RecordingHeader::TAG_TYPE,
            version: 3,
            sub_version: 0,
            mode: 0,
            game_type: 13,
            game_options_flags: 0,
            time_limit: 0,
            end_tick: 600,
            planning_time: 0,
            mesh_tag_id: FourCC(*b"le3e"),
            map_name: "le3e".to_string(),
            version_id: 0,
            initial_seed: 0,
            seed: 0,
            active_plugins: Vec::new(),
            players: Vec::new(),
            teams: Vec::new(),
            monster_initializers: Vec::new(),
        };
        let rec = Recording {
            header: header.clone(),
            tick_commands: vec![TickCommands {
                tick: 900,
                commands: vec![CommandPacket::parse(900, 0, 1, &[])],
            }],
        };
        assert_eq!(recording_total_ticks(&rec), 900);

        header.end_tick = 1500;
        let rec2 = Recording {
            header,
            tick_commands: rec.tick_commands,
        };
        assert_eq!(recording_total_ticks(&rec2), 1500);
    }

    #[test]
    fn hidden_replay_hud_emits_zero_draws_and_ignores_pointer_events() {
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

    #[test]
    fn enemy_and_fallback_team_colors_and_labels_are_stable() {
        let players = mandrake_sim::players::Players::default();
        assert_eq!(team_color_rgb8(&players, -1), ENEMY_TEAM_COLOR);
        assert_eq!(team_color_rgb8(&players, 0), FALLBACK_TEAM_COLORS[0]);
        assert_eq!(team_display_label(&players, &[], -1), "Enemy");
        assert_eq!(team_display_label(&players, &[], 0), "Team 1");
    }
}
