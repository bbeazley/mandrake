use std::collections::HashMap;
use std::time::Duration;

use mandrake_common::FourCC;
use mandrake_m3_sim::{
    M3FadeState, M3GameOutcome, M3GameOutcomeKind, M3MonsterSnapshot, M3SimSnapshot,
};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::M3UnitTag;

use crate::clock::Instant;
use crate::m3_audio::{M3_GAME_SOUND_CASUALTIES, M3_GAME_SOUND_CASUALTY};
use crate::m3_hud::{
    M3HudState, M3HudUnit, M3ScreenFade, M3SelectedUnitInfo, M3SelectedUnitSummary,
    M3SubtitleTracker, compute_team_vitality_pct, format_selected_unit_summary,
    load_m3_mission_title_lines,
};

use super::map::{M3Map, MARKER_FLAG_INVISIBLE, MARKER_TYPE_UNIT, tag_data};
use super::picking::monster_is_hidden_submerged_enemy;
use super::skmd::interpolate_fixed_pos;

pub(super) const END_CELEBRATION_TICKS: u32 = 300;
pub(super) const END_FADE_TICKS: u32 = 60;
pub(super) const SCRIPT_FADE_OPAQUE_THRESHOLD: f32 = 0.99;
pub(super) const MONSTER_ACTION_DYING: u8 = 13;
pub(super) const MONSTER_ACTION_DEAD: u8 = 14;
pub(super) fn compute_script_fade(fade: M3FadeState, sim_tick: u32) -> Option<M3ScreenFade> {
    let elapsed = sim_tick.saturating_sub(fade.start_tick) as f32;
    let in_t = fade.fade_in_ticks.max(1) as f32;
    let alpha = if elapsed <= in_t {
        (elapsed / in_t) * fade.alpha
    } else if fade.fade_out_ticks > 0 {
        let out_elapsed = elapsed - in_t;
        let out_t = fade.fade_out_ticks as f32;
        if out_elapsed >= out_t {
            return None;
        }
        (1.0 - out_elapsed / out_t) * fade.alpha
    } else {
        fade.alpha
    };
    (alpha > 0.001).then_some(M3ScreenFade {
        color: fade.color,
        alpha: alpha.clamp(0.0, 1.0),
    })
}

pub(super) const M3_ENTRY_FADE_IN_DURATION: Duration =
    Duration::from_millis(mandrake_dialogs::fade::MYTH_II.load_fade_in_ms as u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct M3EntryFade {
    pub(super) first_frame_drawn: Option<Instant>,
    pub(super) duration: Duration,
}

impl M3EntryFade {
    pub(super) fn new() -> Self {
        Self {
            first_frame_drawn: None,
            duration: M3_ENTRY_FADE_IN_DURATION,
        }
    }

    pub(super) fn alpha(&self, now: Instant) -> f32 {
        let Some(since) = self.first_frame_drawn else {
            return 1.0;
        };
        let duration_secs = self.duration.as_secs_f64();
        if duration_secs <= 0.0 {
            return 0.0;
        }
        let elapsed = now.saturating_duration_since(since).as_secs_f64();
        (1.0 - (elapsed / duration_secs) as f32).clamp(0.0, 1.0)
    }

    pub(super) fn mark_first_frame_drawn(&mut self, now: Instant) {
        if self.first_frame_drawn.is_none() {
            self.first_frame_drawn = Some(now);
        }
    }

    pub(super) fn is_done(&self, now: Instant) -> bool {
        self.first_frame_drawn
            .is_some_and(|since| now.saturating_duration_since(since) >= self.duration)
    }
}

pub(super) fn compose_entry_fade(
    base: Option<M3ScreenFade>,
    entry_alpha: f32,
) -> Option<M3ScreenFade> {
    let entry_alpha = entry_alpha.clamp(0.0, 1.0);
    if entry_alpha <= 0.0 {
        return base;
    }
    let Some(other) = base.filter(|f| f.alpha > 0.0) else {
        return Some(M3ScreenFade::to_black(entry_alpha));
    };
    let other_alpha = other.alpha.clamp(0.0, 1.0);
    let remaining = 1.0 - entry_alpha;
    let out_alpha = (entry_alpha + other_alpha * remaining).clamp(0.0, 1.0);
    if out_alpha <= 0.0 {
        return None;
    }
    let weight = (other_alpha * remaining) / out_alpha;
    Some(M3ScreenFade {
        color: [
            other.color[0] * weight,
            other.color[1] * weight,
            other.color[2] * weight,
        ],
        alpha: out_alpha,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct M3EndGame {
    pub(super) outcome: M3GameOutcome,
    pub(super) delay_ticks_remaining: u32,
    pub(super) fade_ticks: u32,
    pub(super) min_fade_alpha: f32,
    pub(super) printed_report: bool,
}

impl M3EndGame {
    pub(super) fn with_delay(outcome: M3GameOutcome, delay_ticks_remaining: u32) -> Self {
        Self {
            outcome,
            delay_ticks_remaining,
            fade_ticks: 0,
            min_fade_alpha: 0.0,
            printed_report: false,
        }
    }

    pub(super) fn is_fading(&self) -> bool {
        self.delay_ticks_remaining == 0
    }

    pub(super) fn seed_fade_alpha(&mut self, alpha: f32) {
        let clamped = alpha.clamp(0.0, 1.0);
        if clamped > self.min_fade_alpha {
            self.min_fade_alpha = clamped;
            let seeded_ticks = (clamped * END_FADE_TICKS as f32).ceil() as u32;
            self.fade_ticks = self.fade_ticks.max(seeded_ticks.min(END_FADE_TICKS));
        }
    }

    pub(super) fn finish_delay_if_opaque(&mut self, alpha: f32) -> bool {
        if alpha >= SCRIPT_FADE_OPAQUE_THRESHOLD && self.delay_ticks_remaining > 0 {
            self.delay_ticks_remaining = 0;
            self.min_fade_alpha = 1.0;
            self.fade_ticks = END_FADE_TICKS;
            return true;
        }
        false
    }

    pub(super) fn fade_at_ticks(&self) -> M3ScreenFade {
        let alpha = (self.fade_ticks as f32 / END_FADE_TICKS as f32)
            .max(self.min_fade_alpha)
            .clamp(0.0, 1.0);
        match self.outcome.kind {
            M3GameOutcomeKind::Victory => M3ScreenFade::to_white(alpha),
            M3GameOutcomeKind::Defeat => M3ScreenFade::to_black(alpha),
        }
    }

    pub(super) fn current_fade(&self) -> Option<M3ScreenFade> {
        self.is_fading().then(|| self.fade_at_ticks())
    }

    pub(super) fn step_delay(&mut self) -> bool {
        self.delay_ticks_remaining = self.delay_ticks_remaining.saturating_sub(1);
        self.is_fading()
    }

    pub(super) fn step(&mut self) -> (M3ScreenFade, bool) {
        self.fade_ticks = self.fade_ticks.saturating_add(1);
        let done = self.fade_ticks >= END_FADE_TICKS;
        (self.fade_at_ticks(), done)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn update_hud_units_interpolated_with_set(
    out: &mut Vec<M3HudUnit>,
    mesh: &mandrake_tag::mesh::MeshTag,
    prev_snapshot: Option<&M3SimSnapshot>,
    snapshot: &M3SimSnapshot,
    alpha: f32,
    selected: &[i16],
    selected_scratch: &mut std::collections::HashSet<i16>,
    hovered: Option<i16>,
) {
    out.clear();
    let use_set = selected.len() > 8;
    if use_set {
        selected_scratch.clear();
        selected_scratch.extend(selected.iter().copied());
    }
    let interp_prev = if alpha < 0.9999 { prev_snapshot } else { None };
    let a = alpha.clamp(0.0, 1.0);
    for m in snapshot
        .monsters
        .iter()
        .filter(|m| m.active && !monster_is_hidden_submerged_enemy(m))
    {
        let prev_m = interp_prev.and_then(|ps| {
            ps.monsters
                .get(m.monster_index)
                .filter(|pm| pm.monster_id == m.monster_id && pm.object_index == m.object_index)
        });
        let (world_pos, smooth) = interpolate_fixed_pos(
            mesh,
            prev_m.map(|p| (p.x, p.y, p.z)),
            (m.x, m.y, m.z),
            alpha,
        );
        let cell_pos = if smooth && let Some(pm) = prev_m {
            let ix = pm.x as f32 + m.x.saturating_sub(pm.x) as f32 * a;
            let iy = pm.y as f32 + m.y.saturating_sub(pm.y) as f32 * a;
            (ix / 512.0, iy / 512.0)
        } else {
            (m.x as f32 / 512.0, m.y as f32 / 512.0)
        };
        let health_fraction = if m.max_vitality > 0 {
            (f32::from(m.vitality) / f32::from(m.max_vitality)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let is_selected = if use_set {
            selected_scratch.contains(&m.monster_id)
        } else {
            selected.contains(&m.monster_id)
        };
        out.push(M3HudUnit {
            world_pos,
            cell_pos,
            team: m.team_index,
            controllable: m.controllable,
            is_ambient: m.is_ambient,
            submerged: m.submerged,
            selected: is_selected,
            hovered: hovered == Some(m.monster_id),
            health_fraction,
            radius_cells: 0.65,
        });
    }
}

pub(super) fn update_hud_units_interpolated(
    out: &mut Vec<M3HudUnit>,
    mesh: &mandrake_tag::mesh::MeshTag,
    prev_snapshot: Option<&M3SimSnapshot>,
    snapshot: &M3SimSnapshot,
    alpha: f32,
    selected: &[i16],
    hovered: Option<i16>,
) {
    let mut scratch = std::collections::HashSet::new();
    update_hud_units_interpolated_with_set(
        out,
        mesh,
        prev_snapshot,
        snapshot,
        alpha,
        selected,
        &mut scratch,
        hovered,
    );
}

pub(super) fn hud_units_from_snapshot(
    mesh: &mandrake_tag::mesh::MeshTag,
    snapshot: &M3SimSnapshot,
    selected: &[i16],
    hovered: Option<i16>,
) -> Vec<M3HudUnit> {
    let mut units = Vec::with_capacity(snapshot.monsters.len());
    update_hud_units_interpolated(&mut units, mesh, None, snapshot, 1.0, selected, hovered);
    units
}

pub(super) struct M3UnitNameEntry {
    pub(super) singular: String,
    pub(super) plural: String,
    pub(super) individual_names: Vec<String>,
    pub(super) flavors: Vec<String>,
    pub(super) portrait_tag: Option<FourCC>,
}

pub(super) fn read_stli_strings(archive: &TagArchive, id: FourCC) -> Vec<String> {
    let Some(raw) = tag_data(archive, b"stli", id) else {
        return Vec::new();
    };
    let Ok(list) = mandrake_tag::StringListTag::from_bytes(&raw) else {
        return Vec::new();
    };
    list.strings
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

pub(super) fn load_m3_unit_names(archive: &TagArchive) -> HashMap<FourCC, M3UnitNameEntry> {
    let mut out = HashMap::new();
    for entry in archive.find_tags_by_type(FourCC::new(*b"mons")) {
        let Ok(raw) = archive.get_tag_data(entry) else {
            continue;
        };
        let read_id = |off: usize| -> Option<FourCC> {
            let b = raw.get(off..off + 4)?;
            let id = FourCC::new([b[0], b[1], b[2], b[3]]);
            (id.0 != [0, 0, 0, 0] && id.0 != [0xff, 0xff, 0xff, 0xff]).then_some(id)
        };
        let class_strings = read_id(0x1a8)
            .map(|id| read_stli_strings(archive, id))
            .unwrap_or_default();
        let singular = class_strings
            .first()
            .cloned()
            .unwrap_or_else(|| entry.name.clone());
        let plural = class_strings
            .get(1)
            .cloned()
            .unwrap_or_else(|| format!("{singular}s"));
        let individual_names = read_id(0x1ac)
            .map(|id| read_stli_strings(archive, id))
            .unwrap_or_default();
        let flavors = read_id(0x1b0)
            .map(|id| read_stli_strings(archive, id))
            .unwrap_or_default();
        let portrait_tag = read_id(0x21c);
        out.insert(
            entry.tag_id,
            M3UnitNameEntry {
                singular,
                plural,
                individual_names,
                flavors,
                portrait_tag,
            },
        );
    }
    out
}

pub(super) fn team_vitality_pct_from_snapshot(snapshot: &M3SimSnapshot, team: i16) -> u8 {
    let entries: Vec<(i16, bool, i16, i16)> = snapshot
        .monsters
        .iter()
        .filter(|m| {
            !m.is_ambient
                && (m.active
                    || (!m.alive
                        && (m.action == MONSTER_ACTION_DYING || m.action == MONSTER_ACTION_DEAD)))
        })
        .map(|m| (m.team_index, m.alive, m.vitality, m.max_vitality))
        .collect();
    compute_team_vitality_pct(&entries, team)
}

pub(super) const M3_CASUALTY_BANNER_TICKS: u32 = 180;
pub(super) const M3_CASUALTY_COALESCE_TICKS: u32 = 22;
pub(super) const M3_CASUALTY_VOICE_COOLDOWN_TICKS: u32 = 90;

#[derive(Default)]
pub(super) struct M3CasualtyTracker {
    pub(super) alive_friendly: std::collections::HashSet<i16>,
    pub(super) initialized: bool,
    pub(super) banner_until_tick: Option<u32>,
    pub(super) banner_plural: bool,
    pub(super) pending_voice: Option<(u32, usize)>,
    pub(super) last_voice_tick: Option<u32>,
}

impl M3CasualtyTracker {
    pub(super) fn observe_team_units(
        &mut self,
        tick: u32,
        friendly_units: impl Iterator<Item = (i16, bool)>,
    ) {
        if !self.initialized {
            for (id, alive) in friendly_units {
                if alive {
                    self.alive_friendly.insert(id);
                }
            }
            self.initialized = true;
            return;
        }
        let mut deaths: usize = 0;
        for (id, alive) in friendly_units {
            if alive {
                self.alive_friendly.insert(id);
            } else if self.alive_friendly.remove(&id) {
                deaths += 1;
            }
        }
        if deaths > 0 {
            self.banner_until_tick = Some(tick.saturating_add(M3_CASUALTY_BANNER_TICKS));
            let plural = deaths > 1;
            if let Some((_, sound_idx)) = self.pending_voice.as_mut() {
                *sound_idx = M3_GAME_SOUND_CASUALTIES;
                self.banner_plural = true;
            } else {
                self.banner_plural = plural;
                let ready = self.last_voice_tick.is_none_or(|last| {
                    tick.saturating_sub(last) >= M3_CASUALTY_VOICE_COOLDOWN_TICKS
                });
                if ready {
                    let sound_idx = if plural {
                        M3_GAME_SOUND_CASUALTIES
                    } else {
                        M3_GAME_SOUND_CASUALTY
                    };
                    // Match the original game sound queue's 22-tick coalescing window so rapid
                    // deaths upgrade "Casualty." to "Casualties!" instead of overlapping.
                    self.pending_voice =
                        Some((tick.saturating_add(M3_CASUALTY_COALESCE_TICKS), sound_idx));
                }
            }
        }
    }

    pub(super) fn observe_snapshot(&mut self, snapshot: &M3SimSnapshot, team: i16) {
        self.observe_team_units(
            snapshot.tick,
            snapshot
                .monsters
                .iter()
                .filter(|m| m.team_index == team && !m.is_ambient)
                .map(|m| (m.monster_id, m.alive)),
        );
    }

    pub(super) fn poll_voice(&mut self, tick: u32) -> Option<usize> {
        let (fire_tick, sound_idx) = self.pending_voice?;
        if tick < fire_tick {
            return None;
        }
        self.pending_voice = None;
        self.last_voice_tick = Some(tick);
        Some(sound_idx)
    }

    pub(super) fn current(&self, tick: u32) -> Option<String> {
        let until = self.banner_until_tick?;
        (tick <= until).then(|| {
            if self.banner_plural {
                "Casualties!".to_string()
            } else {
                "Casualty.".to_string()
            }
        })
    }
}

pub(super) fn selected_summary_from_snapshot(
    snapshot: &M3SimSnapshot,
    selected: &[i16],
    unit_names: &HashMap<FourCC, M3UnitNameEntry>,
) -> Option<M3SelectedUnitSummary> {
    if selected.is_empty() {
        return None;
    }
    let mut fallbacks: Vec<String> = Vec::with_capacity(selected.len());
    let mut matched: Vec<&M3MonsterSnapshot> = Vec::with_capacity(selected.len());
    for &id in selected {
        if let Some(m) = snapshot
            .monsters
            .iter()
            .find(|m| m.monster_id == id && m.active && m.alive)
        {
            matched.push(m);
            fallbacks.push(m.unit_tag.to_string());
        }
    }
    let infos: Vec<M3SelectedUnitInfo<'_>> = matched
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            if let Some(entry) = unit_names.get(&m.mons_tag) {
                let individual_name = if entry.individual_names.is_empty() {
                    None
                } else {
                    let i = (m.monster_id.unsigned_abs() as usize) % entry.individual_names.len();
                    Some(entry.individual_names[i].as_str())
                };
                let flavor = if entry.flavors.is_empty() {
                    None
                } else {
                    let i = (m.monster_id.unsigned_abs() as usize) % entry.flavors.len();
                    Some(entry.flavors[i].as_str())
                };
                M3SelectedUnitInfo {
                    singular_name: entry.singular.as_str(),
                    plural_name: entry.plural.as_str(),
                    individual_name,
                    flavor,
                    portrait_tag: entry.portrait_tag,
                    vitality: m.vitality,
                    max_vitality: m.max_vitality,
                    kills: m.kills,
                }
            } else {
                let fallback = fallbacks[idx].as_str();
                M3SelectedUnitInfo {
                    singular_name: fallback,
                    plural_name: fallback,
                    individual_name: None,
                    flavor: None,
                    portrait_tag: None,
                    vitality: m.vitality,
                    max_vitality: m.max_vitality,
                    kills: m.kills,
                }
            }
        })
        .collect();
    format_selected_unit_summary(&infos)
}

pub(super) fn initial_m3_hud_state(map: &M3Map, snapshot: Option<&M3SimSnapshot>) -> M3HudState {
    let units = if let Some(snap) = snapshot {
        hud_units_from_snapshot(&map.mesh.mesh, snap, &[], None)
    } else {
        let half_w = f32::from(map.mesh.mesh.cell_width) * 0.5;
        let half_d = f32::from(map.mesh.mesh.cell_height) * 0.5;
        let unit_palettes: Vec<_> = map
            .mesh
            .mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == MARKER_TYPE_UNIT)
            .collect();
        map.mesh
            .mesh
            .markers
            .iter()
            .filter(|m| m.marker_type == MARKER_TYPE_UNIT && m.flags & MARKER_FLAG_INVISIBLE == 0)
            .map(|m| {
                let col = m.x as f32 / 512.0;
                let row = m.y as f32 / 512.0;
                let y = m.z as f32 / 512.0;
                let pal = unit_palettes.get(m.palette_index as usize);
                let team = pal.map_or(0, |p| p.team_index());
                let is_ambient = pal.is_some_and(|p| {
                    let Some(u_raw) = tag_data(&map.archive, b"unit", p.tag_id) else {
                        return false;
                    };
                    let Ok(unit) = M3UnitTag::from_bytes(&u_raw) else {
                        return false;
                    };
                    let Some(m_raw) = tag_data(&map.archive, b"mons", unit.monster_tag) else {
                        return false;
                    };
                    let has_amb_tag = m_raw.len() >= 0x190
                        && m_raw[0x18c..0x190] != [0xff, 0xff, 0xff, 0xff]
                        && m_raw[0x18c..0x190] != [0, 0, 0, 0];
                    let mclass = m_raw
                        .get(0x1b6..0x1b8)
                        .map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
                    has_amb_tag || mclass == 5 || mclass == 6
                });
                let controllable =
                    team == 0 && !is_ambient && pal.is_none_or(|p| (p.flags & 0x1) == 0);
                M3HudUnit {
                    world_pos: [half_w - col, y, row - half_d],
                    cell_pos: (col, row),
                    team,
                    controllable,
                    is_ambient,
                    submerged: false,
                    selected: false,
                    hovered: false,
                    health_fraction: 1.0,
                    radius_cells: 0.65,
                }
            })
            .collect()
    };
    let (subtitle, subtitle_alpha) = snapshot
        .and_then(|s| {
            let tracker = subtitle_tracker_from_snapshot(&map.archive, s);
            tracker
                .current(s.tick)
                .map(|(text, alpha)| (text.to_owned(), alpha))
        })
        .map_or((None, 0), |(t, a)| (Some(t), a));
    M3HudState {
        title_lines: load_m3_mission_title_lines(&map.archive, &map.mesh),
        subtitle,
        subtitle_alpha,
        team_vitality_pct: snapshot.map_or(100, |s| team_vitality_pct_from_snapshot(s, 0)),
        units,
        ..M3HudState::default()
    }
}

pub(super) fn subtitle_tracker_from_snapshot(
    archive: &TagArchive,
    snapshot: &M3SimSnapshot,
) -> M3SubtitleTracker {
    let mut tracker = M3SubtitleTracker::default();
    for ev in &snapshot.narration_events {
        if let Some(sub) = ev
            .subtitle
            .clone()
            .or_else(|| mandrake_m3_sim::data::resolve_sound_subtitle(archive, ev.sound_tag))
        {
            tracker.push(ev.tick, sub);
        }
    }
    tracker
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use crate::app::game_scene::FrameScene;
    use crate::args::Args;
    use crate::controls::Controls;

    use super::super::hud_sync::*;

    use super::super::skmd::*;
    use super::super::test_support::*;

    use super::super::window::*;

    #[test]
    fn end_game_victory_white_and_defeat_black_fades_exit_cleanly() {
        let mut victory = M3EndGame::with_delay(
            M3GameOutcome {
                kind: M3GameOutcomeKind::Victory,
                end_tick: 100,
                failed_objective: false,
            },
            0,
        );
        assert_eq!(victory.current_fade(), Some(M3ScreenFade::to_white(0.0)));
        let mut done = false;
        let mut last_fade = victory.current_fade().expect("fading");
        for _ in 0..END_FADE_TICKS {
            let (f, d) = victory.step();
            last_fade = f;
            done = d;
        }
        assert!(done);
        assert_eq!(last_fade, M3ScreenFade::to_white(1.0));

        let args = Args::parse_from(["mandrake", "--game", "myth3"]);
        let mut app = M3WindowApp::new(args, test_map(), Controls::default(), None, None);
        app.trigger_end_game_with_delay(
            M3GameOutcome {
                kind: M3GameOutcomeKind::Defeat,
                end_tick: 200,
                failed_objective: true,
            },
            0,
        );
        assert_eq!(app.hud_state.fade, Some(M3ScreenFade::to_black(0.0)));
        assert!(!app.wants_exit());
        for _ in 0..END_FADE_TICKS {
            app.step_observer();
        }
        assert!(app.wants_exit());
        assert_eq!(app.hud_state.fade, Some(M3ScreenFade::to_black(1.0)));
    }

    #[test]
    fn end_game_celebration_delay_steps_sim_before_fading_and_exiting() {
        let args = Args::parse_from(["mandrake", "--game", "myth3"]);
        let mut app = M3WindowApp::new(args, test_map(), Controls::default(), None, None);
        let start_tick = app.sim_tick;
        app.trigger_end_game_with_delay(
            M3GameOutcome {
                kind: M3GameOutcomeKind::Victory,
                end_tick: start_tick,
                failed_objective: false,
            },
            END_CELEBRATION_TICKS,
        );
        assert_eq!(app.hud_state.fade, None);
        assert!(!app.wants_exit());
        assert!(
            !app.emitted_narrator_sounds.iter().any(|&(_, idx, tag)| {
                idx == crate::m3_audio::M3_GAME_SOUND_GAME_OVER || tag == FourCC(*b"gaov")
            }),
            "single-player end_game should not emit Game Over narrator sound"
        );

        for _ in 0..(END_CELEBRATION_TICKS - 1) {
            app.step_observer();
        }
        assert_eq!(app.sim_tick, start_tick + END_CELEBRATION_TICKS - 1);
        assert_eq!(app.hud_state.fade, None);
        assert!(!app.wants_exit());

        app.step_observer();
        assert_eq!(app.sim_tick, start_tick + END_CELEBRATION_TICKS);
        assert_eq!(app.hud_state.fade, Some(M3ScreenFade::to_white(0.0)));
        assert!(!app.wants_exit());

        for _ in 0..END_FADE_TICKS {
            app.step_observer();
        }
        assert_eq!(app.sim_tick, start_tick + END_CELEBRATION_TICKS);
        assert!(app.wants_exit());
        assert_eq!(app.hud_state.fade, Some(M3ScreenFade::to_white(1.0)));
    }

    #[test]
    fn end_game_script_fade_to_white_is_monotonic_and_skips_double_fade() {
        let args = Args::parse_from(["mandrake", "--game", "myth3"]);
        let mut app = M3WindowApp::new(args, test_map(), Controls::default(), None, None);
        let mut snap = test_snapshot(Vec::new());
        snap.tick = 100;
        snap.fade = Some(M3FadeState {
            color: [1.0, 1.0, 1.0],
            alpha: 1.0,
            fade_in_ticks: 60,
            fade_out_ticks: 0,
            start_tick: 100,
        });
        app.latest_snapshot = Some(snap);
        app.trigger_end_game_with_delay(
            M3GameOutcome {
                kind: M3GameOutcomeKind::Victory,
                end_tick: 100,
                failed_objective: false,
            },
            END_CELEBRATION_TICKS,
        );

        let mut prev_alpha = 0.0_f32;
        let mut steps = 0_u32;
        while !app.wants_exit() && steps < END_CELEBRATION_TICKS {
            if let Some(s) = app.latest_snapshot.as_mut() {
                s.tick += 1;
            }
            app.step_observer();
            steps += 1;
            let alpha = app.hud_state.fade.map_or(0.0, |f| f.alpha);
            assert!(
                alpha >= prev_alpha - 1e-6,
                "fade alpha dropped from {prev_alpha} to {alpha} at step {steps}"
            );
            prev_alpha = alpha;
        }
        assert!(app.wants_exit());
        assert!(
            steps <= 65,
            "should exit promptly once scripted fade reaches full white, took {steps} steps"
        );
        assert_eq!(app.hud_state.fade, Some(M3ScreenFade::to_white(1.0)));

        let args = Args::parse_from(["mandrake", "--game", "myth3"]);
        let mut partial_app = M3WindowApp::new(args, test_map(), Controls::default(), None, None);
        let mut partial_snap = test_snapshot(Vec::new());
        partial_snap.tick = 200;
        partial_snap.fade = Some(M3FadeState {
            color: [1.0, 1.0, 1.0],
            alpha: 1.0,
            fade_in_ticks: 60,
            fade_out_ticks: 0,
            start_tick: 170,
        });
        partial_app.latest_snapshot = Some(partial_snap);
        partial_app.trigger_end_game_with_delay(
            M3GameOutcome {
                kind: M3GameOutcomeKind::Victory,
                end_tick: 200,
                failed_objective: false,
            },
            1,
        );

        partial_app.step_observer();
        let handoff_alpha = partial_app.hud_state.fade.expect("fading").alpha;
        assert!(
            handoff_alpha >= 0.5 - 1e-6,
            "handoff alpha should carry forward scripted fade (0.5), got {handoff_alpha}"
        );
        let mut prev = handoff_alpha;
        let mut fade_steps = 0_u32;
        while !partial_app.wants_exit() && fade_steps < END_FADE_TICKS {
            partial_app.step_observer();
            fade_steps += 1;
            let alpha = partial_app.hud_state.fade.expect("fading").alpha;
            assert!(
                alpha >= prev - 1e-6,
                "partial handoff alpha dropped from {prev} to {alpha} at step {fade_steps}"
            );
            prev = alpha;
        }
        assert!(partial_app.wants_exit());
        assert_eq!(fade_steps, 30);
        assert_eq!(
            partial_app.hud_state.fade,
            Some(M3ScreenFade::to_white(1.0))
        );
    }

    #[test]
    fn team_vitality_excludes_inactive_reinforcements_but_counts_dead_casualties() {
        let active_full = make_monster(1, 0, 0, 0, true, *b"warr");
        let mut inactive_unspawned = make_monster(2, 0, 0, 0, false, *b"02kv");
        inactive_unspawned.active = false;
        inactive_unspawned.alive = false;
        inactive_unspawned.action = 0;

        let snap_before = test_snapshot(vec![active_full.clone(), inactive_unspawned.clone()]);
        assert_eq!(team_vitality_pct_from_snapshot(&snap_before, 0), 100);

        let mut dead_casualty = make_monster(3, 0, 0, 0, true, *b"warr");
        dead_casualty.active = false;
        dead_casualty.alive = false;
        dead_casualty.vitality = 0;
        dead_casualty.action = MONSTER_ACTION_DEAD;

        let snap_after = test_snapshot(vec![active_full, inactive_unspawned, dead_casualty]);
        assert_eq!(team_vitality_pct_from_snapshot(&snap_after, 0), 50);
    }

    #[test]
    fn casualty_tracker_triggers_on_friendly_death_and_expires() {
        let mut tracker = M3CasualtyTracker::default();
        tracker.observe_team_units(10, [(1, true), (2, true)].into_iter());
        assert_eq!(tracker.current(10), None);
        assert_eq!(tracker.poll_voice(10), None);

        tracker.observe_team_units(50, [(1, true), (2, false)].into_iter());
        assert_eq!(tracker.current(50).as_deref(), Some("Casualty."));
        assert_eq!(
            tracker.poll_voice(50 + M3_CASUALTY_COALESCE_TICKS - 1),
            None
        );
        assert_eq!(
            tracker.poll_voice(50 + M3_CASUALTY_COALESCE_TICKS),
            Some(M3_GAME_SOUND_CASUALTY)
        );
        assert_eq!(
            tracker.current(50 + M3_CASUALTY_BANNER_TICKS).as_deref(),
            Some("Casualty.")
        );
        assert_eq!(tracker.current(50 + M3_CASUALTY_BANNER_TICKS + 1), None);
    }

    #[test]
    fn casualty_tracker_coalesces_plural_and_throttles_cooldown() {
        let mut tracker = M3CasualtyTracker::default();
        tracker.observe_team_units(10, [(1, true), (2, true), (3, true), (4, true)].into_iter());

        tracker.observe_team_units(
            50,
            [(1, false), (2, true), (3, true), (4, true)].into_iter(),
        );
        assert_eq!(tracker.current(50).as_deref(), Some("Casualty."));
        tracker.observe_team_units(
            60,
            [(1, false), (2, false), (3, true), (4, true)].into_iter(),
        );
        assert_eq!(tracker.current(60).as_deref(), Some("Casualties!"));
        assert_eq!(
            tracker.poll_voice(50 + M3_CASUALTY_COALESCE_TICKS),
            Some(M3_GAME_SOUND_CASUALTIES)
        );

        let fired_at = 50 + M3_CASUALTY_COALESCE_TICKS;
        tracker.observe_team_units(
            fired_at + 10,
            [(1, false), (2, false), (3, false), (4, true)].into_iter(),
        );
        assert_eq!(
            tracker.poll_voice(fired_at + 10 + M3_CASUALTY_COALESCE_TICKS),
            None
        );

        let after_cooldown = fired_at + M3_CASUALTY_VOICE_COOLDOWN_TICKS;
        tracker.observe_team_units(
            after_cooldown,
            [(1, false), (2, false), (3, false), (4, false)].into_iter(),
        );
        assert_eq!(
            tracker.poll_voice(after_cooldown + M3_CASUALTY_COALESCE_TICKS),
            Some(M3_GAME_SOUND_CASUALTY)
        );

        let args = Args::parse_from(["mandrake", "--game", "myth3"]);
        let mut app = M3WindowApp::new(args, test_map(), Controls::default(), None, None);
        app.casualty_tracker
            .observe_team_units(0, [(1, true), (2, true)].into_iter());
        app.casualty_tracker
            .observe_team_units(1, [(1, false), (2, true)].into_iter());
        for _ in 0..=M3_CASUALTY_COALESCE_TICKS {
            app.step_sim_once();
        }
        assert!(
            app.emitted_narrator_sounds
                .iter()
                .any(|&(_, idx, tag)| idx == M3_GAME_SOUND_CASUALTY && tag == FourCC(*b"casu")),
            "expected casualty narrator sound on friendly death"
        );
    }

    #[test]
    fn m3_01yu_narration_subtitles_resolve_from_soun_and_stli() {
        let dir = mandrake_m3_sim::data::m3_dir();
        if !dir.join("tags/small.tag").is_file() {
            return;
        }
        let archive = mandrake_tag::m3::open_m3_tags(&dir).expect("open Myth III tags");
        assert_eq!(
            mandrake_m3_sim::data::resolve_sound_subtitle(&archive, FourCC(*b"01td")).as_deref(),
            Some("The devils! They are coming!")
        );
        assert_eq!(
            mandrake_m3_sim::data::resolve_sound_subtitle(&archive, FourCC(*b"01aw")).as_deref(),
            Some("Anyone who can hold a sword, gather to the Shrine!")
        );
        assert_eq!(
            mandrake_m3_sim::data::resolve_sound_subtitle(&archive, FourCC(*b"01tu")).as_deref(),
            Some("The time for running is over. We must make our stand here.")
        );
        assert_eq!(
            mandrake_m3_sim::data::resolve_sound_subtitle(&archive, FourCC(*b"01tx")).as_deref(),
            Some("We're winning lads!  Don't give up!")
        );
        assert_eq!(
            mandrake_m3_sim::data::resolve_sound_subtitle(&archive, FourCC(*b"casu")),
            None
        );

        let mut sim = mandrake_m3_sim::M3Sim::new_solo(&archive, FourCC(*b"01yu"), 2, 1)
            .expect("load 01yu solo");
        let mut narrations = Vec::new();
        for _ in 0..400 {
            sim.step().expect("step 01yu");
            narrations.extend(sim.drain_narration_events());
        }
        let texts: Vec<&str> = narrations
            .iter()
            .filter_map(|ev| ev.subtitle.as_deref())
            .collect();
        assert!(
            texts.contains(&"The devils! They are coming!"),
            "missing 01td subtitle in {texts:?}"
        );
        assert!(
            texts.contains(&"Anyone who can hold a sword, gather to the Shrine!"),
            "missing 01aw subtitle in {texts:?}"
        );
        assert!(
            texts.contains(&"The time for running is over. We must make our stand here."),
            "missing 01tu subtitle in {texts:?}"
        );
        assert!(
            texts.iter().all(|t| !t.contains("NOT NOW")),
            "map-action editor label leaked into subtitles: {texts:?}"
        );
    }

    #[test]
    fn hud_unit_indicators_interpolate_between_prev_and_cur_snapshots() {
        let map = test_map();
        let mut prev_m = make_monster(7, 4096, 6144, 0, true, *b"bers");
        prev_m.monster_index = 0;
        prev_m.object_index = 3;
        prev_m.z = 512;
        let mut cur_m = make_monster(7, 4608, 6656, 0, true, *b"bers");
        cur_m.monster_index = 0;
        cur_m.object_index = 3;
        cur_m.z = 1024;

        let prev_snap = test_snapshot(vec![prev_m.clone()]);
        let cur_snap = test_snapshot(vec![cur_m.clone()]);
        let mut units = Vec::new();

        update_hud_units_interpolated(
            &mut units,
            &map.mesh.mesh,
            Some(&prev_snap),
            &cur_snap,
            0.0,
            &[7],
            None,
        );
        assert_eq!(units.len(), 1);
        let p0 = units[0].world_pos;
        let c0 = units[0].cell_pos;

        update_hud_units_interpolated(
            &mut units,
            &map.mesh.mesh,
            Some(&prev_snap),
            &cur_snap,
            0.5,
            &[7],
            None,
        );
        let pm = units[0].world_pos;
        let cm = units[0].cell_pos;

        update_hud_units_interpolated(
            &mut units,
            &map.mesh.mesh,
            Some(&prev_snap),
            &cur_snap,
            1.0,
            &[7],
            None,
        );
        let p1 = units[0].world_pos;
        let c1 = units[0].cell_pos;

        for axis in 0..3 {
            let expected = (p0[axis] + p1[axis]) * 0.5;
            assert!((pm[axis] - expected).abs() < 1e-5);
        }
        assert!((cm.0 - (c0.0 + c1.0) * 0.5).abs() < 1e-5);
        assert!((cm.1 - (c0.1 + c1.1) * 0.5).abs() < 1e-5);

        let (mesh_pm, _) =
            interpolate_monster_transform(&map.mesh.mesh, Some(&prev_m), &cur_m, 0.5);
        for axis in 0..3 {
            assert!((pm[axis] - mesh_pm[axis]).abs() < 1e-5);
        }
    }

    #[test]
    fn m3_entry_fade_timing_and_composition() {
        let t0 = Instant::now();
        let mut fade = M3EntryFade::new();
        assert_eq!(fade.duration, Duration::from_millis(500));
        assert_eq!(fade.alpha(t0), 1.0);
        assert!(!fade.is_done(t0));
        assert_eq!(fade.alpha(t0 + Duration::from_secs(5)), 1.0);
        assert!(!fade.is_done(t0 + Duration::from_secs(5)));

        let t1 = t0 + Duration::from_millis(400);
        fade.mark_first_frame_drawn(t1);
        assert_eq!(fade.alpha(t1), 1.0);
        assert!(!fade.is_done(t1));

        let mid = t1 + M3_ENTRY_FADE_IN_DURATION / 2;
        assert!((fade.alpha(mid) - 0.5).abs() < 0.01);
        assert!(!fade.is_done(mid));

        let end = t1 + M3_ENTRY_FADE_IN_DURATION;
        assert_eq!(fade.alpha(end), 0.0);
        assert!(fade.is_done(end));

        assert_eq!(compose_entry_fade(None, 0.0), None);
        assert_eq!(
            compose_entry_fade(None, 0.5),
            Some(M3ScreenFade::to_black(0.5))
        );
        assert_eq!(
            compose_entry_fade(Some(M3ScreenFade::to_black(1.0)), 0.5),
            Some(M3ScreenFade::to_black(1.0))
        );
        let white_under_half_black =
            compose_entry_fade(Some(M3ScreenFade::to_white(1.0)), 0.5).expect("composed fade");
        assert!((white_under_half_black.alpha - 1.0).abs() < 1e-5);
        for c in white_under_half_black.color {
            assert!((c - 0.5).abs() < 1e-5);
        }
        assert_eq!(
            compose_entry_fade(Some(M3ScreenFade::to_white(0.75)), 1.0),
            Some(M3ScreenFade::to_black(1.0))
        );
        assert_eq!(
            compose_entry_fade(Some(M3ScreenFade::to_white(0.75)), 0.0),
            Some(M3ScreenFade::to_white(0.75))
        );
    }
}
