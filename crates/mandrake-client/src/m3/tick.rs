use mandrake_common::FourCC;
use mandrake_m3_render::{M3SelectionTeamKind, M3SelectionUnitDraw};
use mandrake_m3_sim::formations::{FormationDefinition, build_formation};
use mandrake_m3_sim::{M3CameraAction, M3GameOutcome, M3GameOutcomeKind, M3PlayerCommand, M3Sim};
use mandrake_view::model_surfaces::WorldFrame;
use tracing::warn;

#[cfg(not(target_arch = "wasm32"))]
use crate::app::game_scene::GameScene;
use crate::camera_control::FLAG_MOVE;
use crate::clock::Instant;
use crate::controls::{self, ControlAction};
use crate::game_speed::GAME_SPEEDS;
use crate::m3_audio::m3_listener;
use crate::m3_hud::{M3_POPUP_ACTION_HOLD_TICKS, M3ScreenFade};
use crate::picking::{ray_terrain_intersection, unproject_cursor};
use crate::ui_scale::{UiScale, UiScaleMode};

use super::effects::{M3GroundMarkerKind, m3_marker_kind_for_slot};
use super::game_scene::*;
use super::hud_sync::{
    END_CELEBRATION_TICKS, M3EndGame, M3EntryFade, compute_script_fade, m3_local_team_eliminated,
    selected_summary_from_snapshot_with_players, sync_m3_hud_flags, sync_m3_observer_minimap,
    team_vitality_pct_from_snapshot,
};
use super::input::{
    M3RightOrbitDrag, M3SavedCameraPose, M3ScriptedCameraPan, axes_nonzero, input_action_from_axes,
};
use super::map::place_camera_at;
use super::picking::{facing_angle_between, monster_is_hidden_submerged_enemy, world_to_m3_fixed};

impl M3WindowApp {
    pub(super) fn local_team_index(&self) -> i16 {
        self.sim.as_ref().map_or(0, M3Sim::local_player_team)
    }

    pub(super) fn view_team_index(&self) -> i16 {
        let local_team = self.local_team_index();
        let is_mp = self.sim.as_ref().is_some_and(M3Sim::is_network_game);
        let eliminated = self
            .sim
            .as_ref()
            .is_some_and(|s| m3_local_team_eliminated(s, local_team));
        if local_team < 0 || (is_mp && (self.is_replay || eliminated)) {
            -1
        } else {
            local_team
        }
    }

    pub(super) fn is_network_game(&self) -> bool {
        self.net.is_some()
    }

    pub(super) fn sync_fps_text(&mut self) {
        let mut buf = [0u8; 32];
        self.hud_sync.hud_state.fps_text = self
            .fps
            .write_text(&mut buf)
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    }

    pub(super) fn show_popup(
        &mut self,
        title: impl Into<String>,
        value: Option<String>,
        hold_ticks: u32,
    ) {
        self.hud_sync
            .popup_tracker
            .push(self.hud_sync.marker_tick, title, value, hold_ticks);
        self.hud_sync.hud_state.popup = self
            .hud_sync
            .popup_tracker
            .current(self.hud_sync.marker_tick);
    }

    pub(super) fn notify_quicksave(&mut self, succeeded: bool) {
        let (title, value) = self
            .hud_sync
            .notification_strings
            .quicksave_notification(succeeded);
        self.show_popup(title, Some(value), M3_POPUP_ACTION_HOLD_TICKS);
    }

    pub(super) fn notify_screenshot_saved(&mut self) {
        let (title, value) = self.hud_sync.notification_strings.screenshot_notification();
        self.show_popup(title, value, M3_POPUP_ACTION_HOLD_TICKS);
    }

    pub(super) fn toggle_fps_display(&mut self) {
        self.fps.toggle();
        self.sync_fps_text();
        let (title, value) = self
            .hud_sync
            .notification_strings
            .fps_notification(self.hud_sync.hud_state.fps_text.is_some());
        self.show_popup(title, Some(value), M3_POPUP_ACTION_HOLD_TICKS);
    }

    pub(super) fn apply_camera_action(&mut self, action: M3CameraAction) {
        if !self.is_replay {
            self.camera_rig.camera_control.flags = action.control_flags;
            if let Some(keep) = action.keep_control {
                self.camera_rig.camera_control.keep_control = keep;
            }
            if action.control_flags == 0 {
                self.camera_rig.camera_control.keep_control = false;
                self.camera_rig.scripted_camera_pan = None;
            } else if (action.control_flags & FLAG_MOVE) == 0 {
                self.camera_rig.scripted_camera_pan = None;
            }
            if let Some(mv) = action.movement {
                if mv.save_current {
                    self.camera_rig.saved_camera_pose = Some(M3SavedCameraPose {
                        origin_xz: [
                            self.camera_rig.observer.origin[0],
                            self.camera_rig.observer.origin[2],
                        ],
                        yaw: self.camera_rig.observer.yaw,
                        zoom: self.camera_rig.observer.zoom,
                    });
                }
                self.camera_rig.scripted_camera_pan = Some(M3ScriptedCameraPan::from_move(
                    &self.map.mesh.mesh,
                    &self.camera_rig.observer,
                    mv,
                    self.camera_rig.saved_camera_pose,
                    self.camera_rig.camera_control.limits.as_ref(),
                ));
            }
        }
        if let Some(shake) = action.shake {
            self.camera_rig.camera_control.set_observer_shaking(
                -1,
                shake.intensity,
                shake.duration_ticks,
                action.tick as i32,
            );
        }
    }

    pub(super) fn apply_camera_shake(&mut self) {
        if !self.camera_rig.camera_control.shake.active {
            return;
        }
        let frame = WorldFrame {
            half_width: f32::from(self.map.mesh.mesh.cell_width) * 0.5,
            half_height: f32::from(self.map.mesh.mesh.cell_height) * 0.5,
        };
        crate::camera_control::shake_camera(
            &mut self.camera_rig.camera_control,
            &mut self.camera_rig.render_camera,
            frame,
            self.sim_tick as i32,
        );
    }

    pub(super) fn sync_camera_hint(&mut self) {
        let Some(snapshot) = self.latest_snapshot.as_ref() else {
            return;
        };
        let actions: Vec<M3CameraAction> = snapshot
            .camera_actions
            .iter()
            .copied()
            .filter(|a| {
                self.camera_rig
                    .last_applied_camera_seq
                    .is_none_or(|last| a.seq > last)
            })
            .collect();
        let meef_shakes: Vec<(i16, u32)> = snapshot
            .mesh_effects
            .iter()
            .filter(|m| m.camera_shake >= 0 && m.time <= 1)
            .filter(|m| {
                m.time == 0
                    || !self.prev_snapshot.as_ref().is_some_and(|prev| {
                        prev.mesh_effects.iter().any(|pm| {
                            pm.def_tag == m.def_tag
                                && pm.center_cell_x == m.center_cell_x
                                && pm.center_cell_y == m.center_cell_y
                                && pm.time == 0
                        })
                    })
            })
            .map(|m| (m.camera_shake, snapshot.tick))
            .collect();
        let fallback_hint = if snapshot.camera_actions.is_empty() {
            snapshot.camera_hint
        } else {
            None
        };

        for (mode, tick) in meef_shakes {
            self.camera_rig
                .camera_control
                .set_observer_shaking(mode, -1, -1, tick as i32);
        }

        if !actions.is_empty() {
            for action in actions {
                self.camera_rig.last_applied_camera_seq = Some(action.seq);
                self.camera_rig.last_applied_camera_hint_tick = Some(action.tick);
                self.apply_camera_action(action);
            }
            return;
        }

        let Some(hint) = fallback_hint else {
            return;
        };
        if self.camera_rig.last_applied_camera_hint_tick == Some(hint.tick) {
            return;
        }
        self.camera_rig.last_applied_camera_hint_tick = Some(hint.tick);
        self.camera_rig.scripted_camera_pan = Some(M3ScriptedCameraPan::from_hint(
            &self.map.mesh.mesh,
            &self.camera_rig.observer,
            hint,
            self.camera_rig.camera_control.limits.as_ref(),
        ));
    }

    pub(super) fn formation_def(&self) -> FormationDefinition {
        self.sim
            .as_ref()
            .map(|sim| sim.data.formation_def)
            .unwrap_or(FormationDefinition::STATIC_DEFAULT)
    }

    pub(super) fn start_target_object_highlight(
        &mut self,
        object_index: i16,
        object_identifier: i16,
    ) {
        self.hud_sync.target_object_highlight = Some(M3TargetObjectHighlight {
            object_index,
            object_identifier,
            remaining_ticks: M3_TARGET_HIGHLIGHT_TICKS,
        });
    }

    pub(super) fn tick_target_object_highlight(&mut self) {
        if let Some(hl) = self.hud_sync.target_object_highlight.as_mut() {
            hl.remaining_ticks = hl.remaining_ticks.saturating_sub(1);
            if hl.remaining_ticks == 0 {
                self.hud_sync.target_object_highlight = None;
            }
        }
    }

    pub(super) fn show_all_status_bars(&self) -> bool {
        self.input.caps_lock_key.is_down()
            && matches!(
                self.input.controls.options.caps_lock,
                controls::CapsLock::SelectionBoxes | controls::CapsLock::HealthBars
            )
    }

    pub(super) fn active_target_object_ring(&self) -> Option<M3SelectionUnitDraw> {
        let hl = self.hud_sync.target_object_highlight?;
        if hl.remaining_ticks == 0 {
            return None;
        }
        let sim = self.sim.as_ref()?;
        let obj_idx = usize::try_from(hl.object_index).ok()?;
        let obj = sim.objects.get(obj_idx)?;
        if (obj.flags & mandrake_m3_sim::physics::OBJ_FLAG_INACTIVE) != 0
            || obj.identifier != hl.object_identifier
        {
            return None;
        }
        let selectable = obj
            .object_tag
            .and_then(|tag| sim.data.object_defs.get(&tag))
            .is_some_and(|def| (def.flags & 1) != 0);
        if !selectable {
            return None;
        }
        let radius_cells = if obj.is_skeletal && obj.col_radius > 0 {
            f32::from(obj.col_radius) / 512.0
        } else {
            (f32::from(obj.radius.max(0)) / 512.0) * 3.0
        }
        .max(0.25);
        Some(M3SelectionUnitDraw {
            cell_xy: [obj.x as f32 / 512.0, obj.y as f32 / 512.0],
            radius_cells,
            height_cells: 0.0,
            team_kind: M3SelectionTeamKind::UncontrollableAlly,
            selected: true,
            hovered: false,
            show_status_bars: false,
            submerged: false,
            health_fraction: None,
            mana_fraction: None,
        })
    }

    pub(super) fn spawn_move_ground_markers(
        &mut self,
        unit_ids: &[i16],
        point: (i32, i32),
        formation: i16,
        facing: Option<u16>,
    ) {
        if unit_ids.is_empty() {
            return;
        }
        let resolved_facing = facing.unwrap_or_else(|| {
            self.selection_centroid()
                .map_or(0, |c| facing_angle_between(c, point))
        });
        let def = self.formation_def();
        let slots = build_formation(
            &def,
            formation,
            point,
            resolved_facing,
            unit_ids.len() as i32,
        );
        let (mesh, impassable_mask) = match self.sim.as_ref() {
            Some(sim) => (&sim.data.mesh.mesh, sim.selection_impassable_mask(unit_ids)),
            None => (&self.map.mesh.mesh, 0),
        };
        self.hud_sync.ground_markers.clear_timed();
        for ((sx, sy), _) in slots {
            let kind = m3_marker_kind_for_slot(
                mesh,
                sx,
                sy,
                impassable_mask,
                M3GroundMarkerKind::Destination,
            );
            self.hud_sync
                .ground_markers
                .spawn_timed(kind, [sx, sy], self.hud_sync.marker_tick);
        }
    }

    pub(super) fn spawn_attack_ground_marker(&mut self, fixed_pos: [i32; 3]) {
        self.hud_sync.ground_markers.clear_timed();
        self.hud_sync.ground_markers.spawn_timed(
            M3GroundMarkerKind::Attack,
            [fixed_pos[0], fixed_pos[1]],
            self.hud_sync.marker_tick,
        );
    }

    pub(super) fn update_gesture_preview_markers(&mut self, unit_ids: &[i16]) {
        let Some((p0, p1)) = self.input.selection_machine.held_gesture() else {
            self.hud_sync.ground_markers.clear_preview();
            return;
        };
        if unit_ids.is_empty() {
            self.hud_sync.ground_markers.clear_preview();
            return;
        }
        let unproject_fixed = |p: (i16, i16)| -> Option<(i32, i32)> {
            if self.input.minimap_order_drag {
                return self.minimap_drag_point_at(f32::from(p.0), f32::from(p.1));
            }
            let (origin, dir) = unproject_cursor(
                f32::from(p.0),
                f32::from(p.1),
                self.render_host.size.0,
                self.render_host.size.1,
                &self.camera_rig.render_camera,
            );
            let hit = ray_terrain_intersection(origin, dir, &self.map.mesh.mesh)?;
            Some(world_to_m3_fixed(&self.map.mesh.mesh, hit))
        };
        let Some(start_fixed) = unproject_fixed(p0) else {
            self.hud_sync.ground_markers.clear_preview();
            return;
        };
        let facing = unproject_fixed(p1)
            .map(|end_fixed| facing_angle_between(start_fixed, end_fixed))
            .unwrap_or(0);
        let def = self.formation_def();
        let slots = build_formation(
            &def,
            self.input.active_formation,
            start_fixed,
            facing,
            unit_ids.len() as i32,
        );
        let (mesh, impassable_mask) = match self.sim.as_ref() {
            Some(sim) => (&sim.data.mesh.mesh, sim.selection_impassable_mask(unit_ids)),
            None => (&self.map.mesh.mesh, 0),
        };
        let preview = slots
            .into_iter()
            .map(|((sx, sy), _)| {
                let kind = m3_marker_kind_for_slot(
                    mesh,
                    sx,
                    sy,
                    impassable_mask,
                    M3GroundMarkerKind::Waypoint,
                );
                (kind, [sx, sy])
            })
            .collect();
        self.hud_sync.ground_markers.set_preview(preview);
    }

    pub(super) fn sound_listener(&self) -> mandrake_audio::sound_manager::SoundListener {
        m3_listener(&self.map.mesh.mesh, &self.camera_rig.camera)
    }

    pub(super) fn emit_unit_voice(&mut self, unit_ids: &[i16], sound_type: i8) {
        const VOICE_COOLDOWN_TICKS: u32 = 15;
        if unit_ids.is_empty() || self.is_replay || self.hud_sync.end_game.is_some() {
            return;
        }
        if let Some(last) = self.last_voice_tick
            && self.hud_sync.marker_tick.wrapping_sub(last) < VOICE_COOLDOWN_TICKS
        {
            return;
        }
        let Some(snap) = self.latest_snapshot.as_ref() else {
            return;
        };
        let group: Vec<(FourCC, [i32; 3])> = unit_ids
            .iter()
            .filter_map(|&id| {
                snap.monsters
                    .iter()
                    .find(|m| m.active && m.controllable && m.monster_id == id)
                    .map(|m| (m.mons_tag, [m.x, m.y, m.z]))
            })
            .collect();
        let resolved = if let Some(sim) = self.sim.as_ref() {
            mandrake_m3_sim::resolve_monster_group_sound(&sim.data, &group, sound_type)
        } else {
            None
        };
        let Some((sound_tag, pos)) = resolved else {
            return;
        };
        self.last_voice_tick = Some(self.hud_sync.marker_tick);
        let ev = mandrake_m3_sim::M3SoundEvent {
            tick: self.sim_tick,
            sound_tag,
            position: Some(pos),
        };
        #[cfg(test)]
        self.emitted_voice_events.push(ev);
        let listener = self.sound_listener();
        self.audio.play_events(&self.map.archive, &[ev], &listener);
    }

    pub(super) fn emit_narrator_sound(
        &mut self,
        sound_index: usize,
        listener: &mandrake_audio::sound_manager::SoundListener,
    ) {
        if let Some(tag_id) = self
            .audio
            .play_game_sound(&self.map.archive, sound_index, listener)
        {
            #[cfg(test)]
            self.emitted_narrator_sounds
                .push((self.sim_tick, sound_index, tag_id));
            let _ = tag_id;
        }
    }

    pub(super) fn ui_for_size(&self, size: (u32, u32)) -> UiScale {
        if self.render_host.ui.window == size {
            return self.render_host.ui;
        }
        let mode = match self.render_host.ui.zoom {
            Some(percent) => UiScaleMode::Zoom(percent),
            None if self.render_host.ui.is_scaled() => UiScaleMode::Lines768,
            None => UiScaleMode::Native,
        };
        UiScale::new(mode, size.0, size.1)
    }

    pub(super) fn prune_selection(&mut self) {
        if self.input.selected_unit_ids.is_empty() {
            return;
        }
        let view_team = self.view_team_index();
        let Some(snap) = self.latest_snapshot.as_ref() else {
            return;
        };
        let looking = self.input.selection_machine.looking();
        self.input.selectable_ids_scratch.clear();
        for m in &snap.monsters {
            if m.active
                && !monster_is_hidden_submerged_enemy(m, view_team)
                && (looking || (m.controllable && view_team >= 0 && m.team_index == view_team))
            {
                self.input.selectable_ids_scratch.insert(m.monster_id);
            }
        }
        let selectable = &self.input.selectable_ids_scratch;
        self.input
            .selected_unit_ids
            .retain(|id| selectable.contains(id));
        if self.input.selected_unit_ids.is_empty() {
            self.input.selection_machine.stop_looking();
            self.exit_formation_mode();
            self.exit_special_targeting_mode();
        }
    }

    pub(super) fn sync_hud_from_snapshot(&mut self) {
        self.prune_selection();
        for (i, group) in self.input.control_groups.iter().enumerate() {
            self.hud_sync.hud_state.populated_unit_sets[i] = !group.is_empty();
        }
        if !self.input.selected_unit_ids.is_empty()
            && self.hud_sync.hud_state.active_bottom_button.is_none()
        {
            self.hud_sync.hud_state.active_bottom_button =
                Some(8 + self.input.active_formation.clamp(0, 9) as usize);
        } else if self.input.selected_unit_ids.is_empty() && self.is_replay {
            self.hud_sync.hud_state.active_bottom_button = None;
        }
        self.sync_console_prompt();
        if let Some(snap) = self.latest_snapshot.as_ref() {
            let local_team = self.local_team_index();
            let is_mp = self.sim.as_ref().is_some_and(M3Sim::is_network_game);
            let local_team_eliminated = self
                .sim
                .as_ref()
                .is_some_and(|s| m3_local_team_eliminated(s, local_team));
            let observer_or_eliminated = self.is_replay || local_team < 0 || local_team_eliminated;
            let alliances = self.sim.as_ref().map_or([0; 16], |s| s.data.alliances);
            self.snapshot_rev = self.snapshot_rev.wrapping_add(1).max(1);
            self.hud_sync.hud_state.local_team = local_team;
            self.hud_sync.hud_state.is_multiplayer = is_mp;
            self.hud_sync.hud_state.alliances = alliances;
            if self.hud_sync.marker_tick == 0 {
                self.hud_sync.hud_state.minimap_blink_tick = snap.tick;
            }
            sync_m3_observer_minimap(
                &mut self.hud_sync.hud_state,
                self.sim.as_ref(),
                self.net.as_ref().map(|n| n.play.header.players.as_slice()),
                self.is_replay,
            );
            sync_m3_hud_flags(&mut self.hud_sync.hud_state, self.sim.as_ref());
            self.hud_sync.hud_state.team_vitality_pct =
                team_vitality_pct_from_snapshot(snap, local_team);
            let owner_context = if let Some(net) = self.net.as_ref() {
                let hdr = &net.play.header;
                let viewer = if observer_or_eliminated {
                    -1
                } else {
                    hdr.local_player
                };
                Some((
                    viewer,
                    (hdr.game_options_flags & mandrake_common::game_options::COOPERATIVE) != 0,
                    hdr.players.as_slice(),
                ))
            } else if let Some(sim) = self.sim.as_ref()
                && sim.is_network_game()
            {
                let hdr = &sim.data.film.header;
                let viewer = if observer_or_eliminated {
                    -1
                } else {
                    hdr.local_player
                };
                Some((
                    viewer,
                    (hdr.game_options_flags & mandrake_common::game_options::COOPERATIVE) != 0,
                    hdr.players.as_slice(),
                ))
            } else {
                None
            };
            self.hud_sync.hud_state.selected_summary = selected_summary_from_snapshot_with_players(
                snap,
                &self.input.selected_unit_ids,
                &self.hud_sync.unit_names,
                local_team,
                owner_context,
            );
            self.hud_sync.hud_state.carried_artifact_text = self.selected_carried_artifact_text();
            if let Some((text, alpha)) = self.hud_sync.subtitle_tracker.current(snap.tick) {
                self.hud_sync.hud_state.subtitle = Some(text.to_owned());
                self.hud_sync.hud_state.subtitle_alpha = alpha;
            } else {
                self.hud_sync.hud_state.subtitle = None;
                self.hud_sync.hud_state.subtitle_alpha = 0;
            }
            let history = self.hud_sync.subtitle_tracker.history();
            if self.hud_sync.hud_state.dialogue_history.len() != history.len()
                || self.hud_sync.hud_state.dialogue_history.last() != history.last()
            {
                self.hud_sync.hud_state.dialogue_history = history.to_vec();
            }
            self.hud_sync.hud_state.event_banner =
                self.hud_sync.casualty_tracker.current(snap.tick);
            if let Some(fade) = self.hud_sync.end_game.and_then(|eg| eg.current_fade()) {
                self.hud_sync.hud_state.fade = Some(fade);
            } else if let Some(fade) = snap.fade {
                self.hud_sync.hud_state.fade = compute_script_fade(fade, snap.tick);
            } else {
                self.hud_sync.hud_state.fade = None;
            }
        } else if let Some(fade) = self.hud_sync.end_game.and_then(|eg| eg.current_fade()) {
            self.hud_sync.hud_state.fade = Some(fade);
        }
    }

    pub(super) fn current_script_fade(&self) -> Option<M3ScreenFade> {
        self.latest_snapshot.as_ref().and_then(|snap| {
            snap.fade
                .and_then(|fade| compute_script_fade(fade, snap.tick))
        })
    }

    pub(super) fn begin_entry_fade(&mut self) {
        self.hud_sync.entry_fade = Some(M3EntryFade::new());
    }

    #[cfg(all(test, feature = "slow-tests"))]
    pub(super) fn effective_fade(&self, now: Instant) -> Option<M3ScreenFade> {
        let entry_alpha = self.hud_sync.entry_fade.map_or(0.0, |f| f.alpha(now));
        super::hud_sync::compose_entry_fade(self.hud_sync.hud_state.fade, entry_alpha)
    }

    pub(super) fn trigger_end_game_with_delay(&mut self, outcome: M3GameOutcome, delay_ticks: u32) {
        if self.hud_sync.end_game.is_some() {
            return;
        }
        let script_fade = self.current_script_fade();
        let mut eg = M3EndGame::with_delay(outcome, delay_ticks);
        if let Some(fade) = script_fade {
            if eg.is_fading() {
                eg.seed_fade_alpha(fade.alpha);
            } else {
                eg.finish_delay_if_opaque(fade.alpha);
            }
        }
        if eg.is_fading() {
            if let Some(sim) = self.sim.as_ref() {
                println!("{}", sim.carnage_report());
                eg.printed_report = true;
            }
            self.hud_sync.hud_state.fade = eg.current_fade();
        }
        self.hud_sync.end_game = Some(eg);
    }

    pub(super) fn push_player_command(&mut self, cmd: M3PlayerCommand) -> bool {
        if self.is_replay || self.hud_sync.end_game.is_some() {
            return false;
        }
        if let Some(sim) = self.sim.as_mut()
            && !sim.sniff_player_command(&cmd)
        {
            return false;
        }
        let voice = match &cmd {
            M3PlayerCommand::Move { unit_ids, .. }
            | M3PlayerCommand::Formation { unit_ids, .. }
            | M3PlayerCommand::Stop { unit_ids }
            | M3PlayerCommand::Scatter { unit_ids }
            | M3PlayerCommand::Guard { unit_ids }
            | M3PlayerCommand::Retreat { unit_ids }
            | M3PlayerCommand::PickUp { unit_ids, .. }
            | M3PlayerCommand::ObjectActivation { unit_ids, .. }
            | M3PlayerCommand::Rotate { unit_ids, .. } => Some((
                unit_ids.clone(),
                mandrake_tag::MonsterSoundType::MOVE_ORDER.0,
            )),
            M3PlayerCommand::Attack { unit_ids, .. }
            | M3PlayerCommand::AttackLocation { unit_ids, .. }
            | M3PlayerCommand::Special { unit_ids, .. } => Some((
                unit_ids.clone(),
                mandrake_tag::MonsterSoundType::ATTACK_ORDER.0,
            )),
            M3PlayerCommand::Taunt { .. } => None,
        };
        if let Some((ids, sound_type)) = voice {
            self.emit_unit_voice(&ids, sound_type);
        }
        #[cfg(test)]
        self.dispatched_commands.push(cmd.clone());
        if let Some(net) = self.net.as_mut() {
            if let Some(sim) = self.sim.as_ref() {
                net.play.queue_player_command(&cmd, sim);
            }
            return true;
        }
        if let Some(sim) = self.sim.as_mut() {
            if let Some(rec) = self.recording.as_mut() {
                rec.record_player_command(sim.tick, &cmd, sim);
            }
            sim.push_player_command(cmd);
        }
        true
    }

    pub(super) fn commandable_selection(&self) -> Vec<i16> {
        if self.input.selection_machine.looking() {
            Vec::new()
        } else {
            self.input.selected_unit_ids.clone()
        }
    }

    pub(super) fn step_sim_once(&mut self) {
        let listener = self.sound_listener();
        let was_waiting_end_game = self
            .hud_sync
            .end_game
            .as_ref()
            .is_some_and(|eg| !eg.is_fading());
        let mut outcome_to_trigger: Option<(M3GameOutcome, u32)> = None;
        let mut sound_events = Vec::new();
        let mut casualty_voice: Option<usize> = None;
        let mut step_deaths: Vec<mandrake_m3_sim::M3DeathVisualEvent> = Vec::new();
        let mut stepped_sim = false;
        if let Some(sim) = self.sim.as_mut() {
            if self.is_replay && sim.tick >= sim.data.film.header.end_tick {
                let outcome = sim.map_actions.game_outcome.unwrap_or(M3GameOutcome {
                    kind: M3GameOutcomeKind::Defeat,
                    end_tick: sim.tick,
                    failed_objective: false,
                });
                outcome_to_trigger = Some((outcome, 0));
            } else {
                if !self.is_replay
                    && sim.tick != 0
                    && (sim.tick & mandrake_m3_sim::SYNC_SNAPSHOT_MASK) == 0
                    && let Some(rec) = self.recording.as_mut()
                {
                    rec.record_sync(sim.tick, sim.rng.state());
                }
                match sim.step() {
                    Ok(()) => {
                        sound_events = sim.drain_sound_events();
                        for ev in sim.drain_narration_events() {
                            if let Some(sub) = ev.subtitle.or_else(|| {
                                mandrake_m3_sim::data::resolve_sound_subtitle(
                                    &self.map.archive,
                                    ev.sound_tag,
                                )
                            }) {
                                self.hud_sync.subtitle_tracker.push(ev.tick, sub);
                            }
                        }
                        self.pending_blood_marks.extend(sim.drain_blood_marks());
                        self.pending_ground_stains.extend(sim.drain_ground_stains());
                        let deaths = sim.drain_death_events();
                        let explosions = sim.drain_explosion_events();
                        if let Some(rm) = self.render_host.ragdolls.as_mut() {
                            if !deaths.is_empty() {
                                rm.push_death_events(&deaths);
                            }
                            if !explosions.is_empty() {
                                rm.push_explosion_events(&explosions);
                            }
                        }
                        step_deaths = deaths;
                        stepped_sim = true;
                        let snap = sim.snapshot();
                        self.sim_tick = snap.tick;
                        self.hud_sync
                            .casualty_tracker
                            .observe_snapshot(&snap, sim.local_player_team());
                        casualty_voice = self.hud_sync.casualty_tracker.poll_voice(snap.tick);
                        if !self.is_replay
                            && self.hud_sync.end_game.is_none()
                            && let Some(outcome) = snap.game_over
                        {
                            outcome_to_trigger = Some((outcome, END_CELEBRATION_TICKS));
                        }
                        self.prev_snapshot = self.latest_snapshot.take();
                        self.latest_snapshot = Some(snap);
                        self.snapshot_rev = self.snapshot_rev.wrapping_add(1).max(1);
                        if let Some(rec) = self.recording.as_mut() {
                            rec.maybe_checkpoint(self.sim_tick);
                        }
                    }
                    Err(stop) => {
                        warn!("Myth III sim stopped at tick {}: {}", sim.tick, stop.reason);
                        crate::crash_report::record_sim_stop(
                            "m3_sim_stop",
                            &format!("tick {}: {}", sim.tick, stop.reason),
                            None,
                        );
                        outcome_to_trigger = Some((
                            M3GameOutcome {
                                kind: M3GameOutcomeKind::Defeat,
                                end_tick: sim.tick,
                                failed_objective: true,
                            },
                            0,
                        ));
                    }
                }
            }
        } else {
            self.sim_tick = self.sim_tick.wrapping_add(1);
            casualty_voice = self.hud_sync.casualty_tracker.poll_voice(self.sim_tick);
        }

        if stepped_sim {
            self.record_m3_kills(&step_deaths);
            self.maybe_capture_m3_checkpoint();
        }
        if !sound_events.is_empty() {
            self.audio
                .play_events(&self.map.archive, &sound_events, &listener);
        }
        if let Some(sound_idx) = casualty_voice {
            self.emit_narrator_sound(sound_idx, &listener);
        }
        if let Some((outcome, delay_ticks)) = outcome_to_trigger {
            self.trigger_end_game_with_delay(outcome, delay_ticks);
        } else if was_waiting_end_game {
            let script_fade = self.current_script_fade();
            if let Some(eg) = self.hud_sync.end_game.as_mut() {
                let transitioned = script_fade
                    .is_some_and(|fade| eg.finish_delay_if_opaque(fade.alpha))
                    || eg.step_delay();
                if transitioned {
                    if let Some(fade) = script_fade {
                        eg.seed_fade_alpha(fade.alpha);
                    }
                    if !eg.printed_report
                        && let Some(sim) = self.sim.as_ref()
                    {
                        println!("{}", sim.carnage_report());
                        eg.printed_report = true;
                    }
                    self.hud_sync.hud_state.fade = eg.current_fade();
                }
            }
        }
        self.sync_camera_hint();
        self.sync_hud_from_snapshot();
    }

    pub(super) fn step_observer(&mut self) {
        self.hud_sync.marker_tick = self.hud_sync.marker_tick.wrapping_add(1);
        self.hud_sync.hud_state.minimap_blink_tick = self.hud_sync.marker_tick;
        self.hud_sync
            .ground_markers
            .prune_expired(self.hud_sync.marker_tick);
        self.tick_target_object_highlight();
        self.hud_sync.hud_state.popup = self
            .hud_sync
            .popup_tracker
            .current(self.hud_sync.marker_tick);
        let orbit_dragging = self.input.middle_drag_last.is_some()
            || matches!(
                self.input.right_orbit_drag,
                Some(M3RightOrbitDrag::Active { .. })
            );
        let edge = match self.input.mouse {
            Some((x, y))
                if !self.render_host.dev_console.is_open()
                    && !orbit_dragging
                    && self.render_host.size.0 > 0
                    && self.render_host.size.1 > 0 =>
            {
                controls::edge_scroll_axes(
                    x,
                    y,
                    self.render_host.size.0 as f32,
                    self.render_host.size.1 as f32,
                    &self.input.controls.options,
                )
            }
            _ => Default::default(),
        };
        let wheel_axes = self
            .input
            .wheel
            .tick(self.input.controls.options.mouse_wheel);
        let mut axes = controls::sum_axes(&[
            self.input.controls.keyboard_axes(&self.input.keys),
            edge,
            wheel_axes,
        ]);
        if !self.is_replay && !self.hud_sync.hud_state.paused && self.hud_sync.end_game.is_none() {
            let input_action = input_action_from_axes(axes);
            if let Some(sim) = self.sim.as_mut()
                && !sim.handle_action_sniffing(&input_action).survives()
            {
                axes = Default::default();
            }
        }
        let camera_locked = self.camera_rig.camera_control.user_camera_locked();
        if !camera_locked && axes_nonzero(axes) {
            self.camera_rig.scripted_camera_pan = None;
            self.disengage_auto_camera();
        }
        self.camera_rig.observer.zoom_locked = self.input.keys.modifiers().shift;
        self.camera_rig.camera_before = self.camera_rig.camera.current_state();
        if let Some(pan) = self.camera_rig.scripted_camera_pan.as_mut() {
            if pan.advance(&mut self.camera_rig.observer) {
                self.camera_rig.scripted_camera_pan = None;
                if camera_locked && !self.camera_rig.camera_control.keep_control {
                    self.camera_rig.camera_control.flags = 0;
                }
            }
        } else if camera_locked {
            crate::camera_control::step_user_observer(
                &self.camera_rig.camera_control,
                &mut self.camera_rig.observer,
                Default::default(),
                None,
            );
        } else if !self.camera_rig.director.is_active() {
            crate::camera_control::step_free_observer(
                &self.camera_rig.camera_control,
                &mut self.camera_rig.observer,
                axes,
                None,
            );
        }
        place_camera_at(
            &self.map.mesh.mesh,
            &self.camera_rig.observer,
            &mut self.camera_rig.camera,
        );
        if !self.input.mouse_input.left
            && !self.input.mouse_input.right
            && self.input.middle_drag_last.is_none()
            && self.input.right_orbit_drag.is_none()
            && self
                .input
                .controls
                .is_held(ControlAction::CenterSelection, &self.input.keys)
        {
            self.center_selection();
        }
        self.camera_rig.render_camera = self.camera_rig.camera.clone();
        self.apply_camera_shake();
        self.poll_selection();

        let listener = self.sound_listener();
        self.audio.update(1, &listener);

        if let Some(eg) = self.hud_sync.end_game.as_mut()
            && eg.is_fading()
        {
            let (fade, done) = eg.step();
            self.hud_sync.hud_state.fade = Some(fade);
            if done {
                self.exit = true;
            }
            return;
        }

        if !self.hud_sync.hud_state.paused
            && self.net.is_none()
            && self.spectator_status().is_none()
            && !self.is_replay_seeking()
        {
            let speed = i32::from(GAME_SPEEDS[self.speed_index]);
            self.speed_accum += speed;
            while self.speed_accum >= 0x100
                && !self
                    .hud_sync
                    .end_game
                    .as_ref()
                    .is_some_and(M3EndGame::is_fading)
            {
                self.speed_accum -= 0x100;
                self.step_sim_once();
            }
        }
    }

    pub(super) fn poll_network_frame(&mut self, observer_polls: u32) {
        let Some(mut net) = self.net.take() else {
            return;
        };
        let polls = if net.takes_polls() { observer_polls } else { 0 };
        let listener = self.sound_listener();
        let local_team = self.local_team_index();
        let mut sound_events = Vec::new();
        let mut casualty_voice: Option<usize> = None;
        let mut outcome_to_trigger: Option<M3GameOutcome> = None;

        let net_frame = if let Some(sim) = self.sim.as_mut() {
            let mut frame = net.frame(sim, polls);
            if frame.stepped > 0 {
                sound_events = sim.drain_sound_events();
                for ev in sim.drain_narration_events() {
                    if let Some(sub) = ev.subtitle.or_else(|| {
                        mandrake_m3_sim::data::resolve_sound_subtitle(
                            &self.map.archive,
                            ev.sound_tag,
                        )
                    }) {
                        self.hud_sync.subtitle_tracker.push(ev.tick, sub);
                    }
                }
                self.pending_blood_marks.extend(sim.drain_blood_marks());
                self.pending_ground_stains.extend(sim.drain_ground_stains());
                let deaths = sim.drain_death_events();
                if let Some(rm) = self.render_host.ragdolls.as_mut() {
                    if !deaths.is_empty() {
                        rm.push_death_events(&deaths);
                    }
                    let explosions = sim.drain_explosion_events();
                    if !explosions.is_empty() {
                        rm.push_explosion_events(&explosions);
                    }
                } else {
                    let _ = sim.drain_explosion_events();
                }
                let _ = deaths;
                let snap = sim.snapshot();
                self.sim_tick = snap.tick;
                let trade_applied = sim
                    .local_unit_trading_state()
                    .is_some_and(|st| st.unit_trading_applied);
                if trade_applied && !self.hud_sync.last_unit_trading_applied {
                    self.hud_sync.last_unit_trading_applied = true;
                    self.hud_sync
                        .casualty_tracker
                        .sync_baseline_snapshot(&snap, local_team);
                } else {
                    self.hud_sync
                        .casualty_tracker
                        .observe_snapshot(&snap, local_team);
                }
                casualty_voice = self.hud_sync.casualty_tracker.poll_voice(snap.tick);
                self.prev_snapshot = frame
                    .penultimate_snapshot
                    .take()
                    .filter(|ps| ps.tick < snap.tick)
                    .or_else(|| self.latest_snapshot.take());
                self.latest_snapshot = Some(snap);
                self.net_sim_step_at = Some(self.last_tick);
                self.snapshot_rev = self.snapshot_rev.wrapping_add(1).max(1);
            }
            if sim.game_over() && self.hud_sync.end_game.is_none() {
                outcome_to_trigger = Some(sim.local_game_outcome().unwrap_or(M3GameOutcome {
                    kind: M3GameOutcomeKind::Defeat,
                    end_tick: sim.tick,
                    failed_objective: false,
                }));
            }
            frame
        } else {
            super::net::M3WindowNetFrame::default()
        };

        for (chat, shown) in net_frame.chats {
            if shown {
                let sender = net.player_name(chat.player);
                let line = if chat.team_only {
                    format!("[Team] {sender}: {}", chat.message)
                } else {
                    format!("{sender}: {}", chat.message)
                };
                self.hud_sync.subtitle_tracker.push(self.sim_tick, line);
            }
        }
        for (_, name) in net_frame.dropped {
            let line = net.left_line(&name);
            self.hud_sync
                .subtitle_tracker
                .push(self.sim_tick, line.clone());
            self.show_popup(line, None, M3_POPUP_ACTION_HOLD_TICKS);
        }
        for oos in net_frame.out_of_sync {
            let line = oos.line_text();
            self.hud_sync
                .subtitle_tracker
                .push(self.sim_tick, line.clone());
            self.show_popup("Out of Sync", Some(line), M3_POPUP_ACTION_HOLD_TICKS);
        }
        if net_frame.host_lost {
            let line = net.host_lost_line();
            self.hud_sync
                .subtitle_tracker
                .push(self.sim_tick, line.clone());
            self.show_popup(line, None, M3_POPUP_ACTION_HOLD_TICKS);
            self.exit = true;
        }
        if !self.managed_by_menus && net.may_leave() {
            self.exit = true;
        }
        self.net = Some(net);

        if !sound_events.is_empty() {
            self.audio
                .play_events(&self.map.archive, &sound_events, &listener);
        }
        if let Some(sound_idx) = casualty_voice {
            self.emit_narrator_sound(sound_idx, &listener);
        }
        if let Some(outcome) = outcome_to_trigger {
            self.trigger_end_game_with_delay(outcome, 0);
        }
        if net_frame.stepped > 0 {
            self.sync_camera_hint();
            self.sync_hud_from_snapshot();
        }
    }

    pub(super) fn tick_to(&mut self, now: Instant) {
        let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::M3Tick);
        self.last_tick = catch_up_from(self.last_tick, now);
        let mut observer_polls: u32 = 0;
        while now.saturating_duration_since(self.last_tick) >= OBSERVER_TICK {
            self.last_tick += OBSERVER_TICK;
            observer_polls = observer_polls.saturating_add(1);
            self.step_observer();
        }
        if self.net.is_some() {
            self.poll_network_frame(observer_polls);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.spectator.is_some() {
            self.poll_spectator_frame(observer_polls);
        }
        if self.is_replay_seeking() {
            self.step_replay_seek_budgeted();
        }
        let alpha = camera_alpha(now.saturating_duration_since(self.last_tick));
        self.render_alpha = if self.net.is_some() || self.spectator_status().is_some() {
            if self
                .hud_sync
                .end_game
                .as_ref()
                .is_some_and(M3EndGame::is_fading)
            {
                1.0
            } else if let Some(step_at) = self.net_sim_step_at {
                camera_alpha(now.saturating_duration_since(step_at))
            } else {
                1.0
            }
        } else if self.hud_sync.hud_state.paused
            || self
                .hud_sync
                .end_game
                .as_ref()
                .is_some_and(M3EndGame::is_fading)
        {
            1.0
        } else {
            let speed = i32::from(GAME_SPEEDS[self.speed_index]);
            if speed > 0 && speed < 0x100 {
                ((self.speed_accum as f32 + alpha * speed as f32) / 256.0).clamp(0.0, 1.0)
            } else {
                alpha
            }
        };
        self.step_auto_camera(now);
        self.camera_rig.render_camera = if alpha < 1.0 {
            self.camera_rig
                .camera
                .interpolate(&self.camera_rig.camera_before, alpha)
        } else {
            self.camera_rig.camera.clone()
        };
        self.apply_camera_shake();
    }

    pub(super) fn auto_camera_allowed(&self) -> bool {
        self.spectator_status().is_some() || self.is_replay
    }

    fn sync_broadcast_auto_camera(&mut self) {
        if let Some(b) = self.broadcast_hud.as_mut() {
            b.state.auto_camera_enabled = self.camera_rig.director.is_enabled();
        }
    }

    pub(super) fn engage_auto_camera(&mut self) {
        if !self.auto_camera_allowed() || self.camera_rig.camera_control.user_camera_locked() {
            return;
        }
        self.camera_rig.scripted_camera_pan = None;
        self.camera_rig.director.engage(&self.camera_rig.observer);
        self.camera_rig.last_director_frame = Instant::now();
        self.sync_broadcast_auto_camera();
    }

    pub(super) fn disengage_auto_camera(&mut self) {
        if self.camera_rig.director.is_active() {
            self.camera_rig.director.disengage();
            self.sync_broadcast_auto_camera();
        }
    }

    pub(super) fn toggle_auto_camera(&mut self) {
        if !self.auto_camera_allowed() || self.camera_rig.camera_control.user_camera_locked() {
            return;
        }
        self.camera_rig.scripted_camera_pan = None;
        let on = self.camera_rig.director.toggle(&self.camera_rig.observer);
        self.camera_rig.last_director_frame = Instant::now();
        self.sync_broadcast_auto_camera();
        tracing::info!("Myth III Auto-Camera {}", if on { "ON" } else { "OFF" });
    }

    pub(super) fn direct_or_glide_minimap(&mut self, cell_x: f32, cell_y: f32) {
        if self.camera_rig.camera_control.user_camera_locked() {
            return;
        }
        self.camera_rig.scripted_camera_pan = None;
        let half_w = f32::from(self.map.mesh.mesh.cell_width) * 0.5;
        let half_d = f32::from(self.map.mesh.mesh.cell_height) * 0.5;
        let wx = half_w - cell_x;
        let wz = cell_y - half_d;
        self.camera_rig
            .director
            .direct_or_glide(wx, wz, self.sim_tick, &self.camera_rig.observer);
        self.camera_rig.last_director_frame = Instant::now();
        self.sync_broadcast_auto_camera();
    }

    pub(super) fn step_auto_camera(&mut self, now: Instant) {
        let dt = now
            .saturating_duration_since(self.camera_rig.last_director_frame)
            .as_secs_f32()
            .min(0.25);
        self.camera_rig.last_director_frame = now;
        if !self.camera_rig.director.is_active()
            || self.camera_rig.camera_control.user_camera_locked()
            || self.camera_rig.scripted_camera_pan.is_some()
        {
            return;
        }
        let Some(sim) = self.sim.as_ref() else {
            return;
        };
        let kill_feed = self
            .broadcast_hud
            .as_ref()
            .map(|b| &b.kill_feed)
            .or_else(|| self.replay_theater.as_ref().map(|t| &t.kill_feed));
        let limits = self.camera_rig.camera_control.limits.as_ref();
        if self.camera_rig.director.step_m3(
            sim,
            (
                self.map.mesh.mesh.cell_width,
                self.map.mesh.mesh.cell_height,
            ),
            kill_feed,
            dt,
            &mut self.camera_rig.observer,
            limits,
        ) {
            place_camera_at(
                &self.map.mesh.mesh,
                &self.camera_rig.observer,
                &mut self.camera_rig.camera,
            );
            self.camera_rig.camera_before = self.camera_rig.camera.current_state();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn poll_spectator_frame(&mut self, observer_polls: u32) {
        let Some(mut spectator) = self.spectator.take() else {
            return;
        };
        spectator.poll_and_queue();
        if spectator.session.has_pending_match_start()
            && let Some(match_start) = spectator.session.take_match_start()
        {
            let game_dir = spectator.game_dir.clone();
            match crate::spectator::m3::load_match(&game_dir, &match_start) {
                Ok((map, sim, player_names)) => {
                    let window = self.render_host.window.clone();
                    let size = self.render_host.size;
                    let focused = self.render_host.focused;
                    let controls = self.input.controls.clone();
                    let audio_link = self.audio_link.clone();
                    let ui_filter = self.render_host.ui_filter;
                    let args = self.args.clone();
                    let prev_broadcast_hud = self.broadcast_hud.take();
                    self.audio.stop_all();
                    self.release_gpu();
                    let next_state = crate::spectator::m3::M3SpectatorState::new(
                        spectator.session,
                        player_names,
                        game_dir,
                    );
                    let mut next = M3WindowApp::new_spectator(
                        args,
                        map,
                        sim,
                        Box::new(next_state),
                        controls,
                        audio_link,
                        ui_filter,
                    );
                    let broadcast =
                        crate::replay_hud::BroadcastSessionData::from_previous(prev_broadcast_hud);
                    let auto_cam = broadcast.state.auto_camera_enabled;
                    next.hud_sync.hud_state.hints_open = broadcast.state.scores_toggled;
                    next.broadcast_hud = Some(broadcast);
                    if auto_cam {
                        next.engage_auto_camera();
                    } else {
                        next.disengage_auto_camera();
                    }
                    next.reseed_m3_alive_monsters();
                    next.sync_broadcast_hud_for_render();
                    next.render_host.window = window;
                    next.render_host.size = size;
                    next.render_host.focused = focused;
                    *self = next;
                    return;
                }
                Err(e) => {
                    tracing::error!(
                        "spectator: failed to load next Myth III match {}: {e:#}",
                        match_start.match_id
                    );
                    spectator.session.fail_transition(format!(
                        "Failed to load match {}: {e}",
                        match_start.match_id
                    ));
                }
            }
        }

        let steps = spectator.session.ticks_to_advance(observer_polls);
        let listener = self.sound_listener();
        let mut sound_events = Vec::new();
        let mut death_events = Vec::new();
        let mut stepped = 0u32;
        let mut penultimate = None;
        if let Some(sim) = self.sim.as_mut() {
            for idx in 0..steps {
                if sim.game_over() {
                    break;
                }
                if idx + 1 == steps && steps > 1 {
                    penultimate = Some(sim.snapshot());
                }
                if let Err(stop) = spectator.net.body(sim) {
                    warn!(
                        "spectator: Myth III sim stopped at tick {}: {stop}",
                        sim.tick
                    );
                    break;
                }
                spectator.session.note_sim_tick(sim.tick);
                stepped += 1;
            }
            if stepped > 0 {
                sound_events = sim.drain_sound_events();
                for ev in sim.drain_narration_events() {
                    if let Some(sub) = ev.subtitle.or_else(|| {
                        mandrake_m3_sim::data::resolve_sound_subtitle(
                            &self.map.archive,
                            ev.sound_tag,
                        )
                    }) {
                        self.hud_sync.subtitle_tracker.push(ev.tick, sub);
                    }
                }
                self.pending_blood_marks.extend(sim.drain_blood_marks());
                self.pending_ground_stains.extend(sim.drain_ground_stains());
                let deaths = sim.drain_death_events();
                if let Some(rm) = self.render_host.ragdolls.as_mut() {
                    if !deaths.is_empty() {
                        rm.push_death_events(&deaths);
                    }
                    let explosions = sim.drain_explosion_events();
                    if !explosions.is_empty() {
                        rm.push_explosion_events(&explosions);
                    }
                } else {
                    let _ = sim.drain_explosion_events();
                }
                death_events = deaths;
                let snap = sim.snapshot();
                self.sim_tick = snap.tick;
                self.prev_snapshot = penultimate
                    .filter(|ps| ps.tick < snap.tick)
                    .or_else(|| self.latest_snapshot.take());
                self.latest_snapshot = Some(snap);
                self.net_sim_step_at = Some(self.last_tick);
                self.snapshot_rev = self.snapshot_rev.wrapping_add(1).max(1);
            }
        }

        for chat in spectator.net.take_chats() {
            let sender = spectator.player_name(chat.player);
            let line = if chat.team_only {
                format!("[Team] {sender}: {}", chat.message)
            } else {
                format!("{sender}: {}", chat.message)
            };
            self.hud_sync.subtitle_tracker.push(self.sim_tick, line);
        }
        let _ = spectator.net.take_sketches();

        self.spectator = Some(spectator);
        if stepped > 0 {
            self.record_m3_kills(&death_events);
        }
        if !sound_events.is_empty() {
            self.audio
                .play_events(&self.map.archive, &sound_events, &listener);
        }
        if stepped > 0 {
            self.sync_camera_hint();
            self.sync_hud_from_snapshot();
        }
    }
}
