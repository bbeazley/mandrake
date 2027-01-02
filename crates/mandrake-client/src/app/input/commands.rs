use super::*;

impl ClientApp {
    pub(in crate::app) fn press_key(&mut self, key: MythKey) {
        if key == BACKQUOTE_KEY
            && self.selection_mode() == command_bar::SELECTION_MODE_INVENTORY
            && !self.controls.options.tilde_ignores_inventory
        {
            self.inventory_select_slot(command_bar::INVENTORY_SLOT_NONE, false, true);
            return;
        }
        let shift = self.held_keys.modifiers().shift;
        let actions = self.controls.actions_for_press(key, &self.held_keys);
        self.number_key_event(key, &actions, false);
        for action in actions {
            if action.engine_id().is_some() {
                self.pending_presses.push((action, shift));
            } else if action == ControlAction::Quit {
                self.quit();
            } else {
                self.dispatch_press(action, shift);
            }
        }
    }

    pub(super) fn repeat_key(&mut self, key: MythKey) {
        let shift = self.held_keys.modifiers().shift;
        let actions = self.controls.actions_for_press(key, &self.held_keys);
        self.number_key_event(key, &actions, true);
        for action in actions {
            if matches!(
                action,
                ControlAction::GameSpeedDown
                    | ControlAction::GameSpeedUp
                    | ControlAction::DarkenLighting
                    | ControlAction::BrightenLighting
            ) {
                self.dispatch_press(action, shift);
            }
        }
    }

    pub(super) fn number_key_event(
        &mut self,
        key: MythKey,
        actions: &[ControlAction],
        repeat: bool,
    ) {
        use selection_input as si;
        let mut flags = si::ActionFlags::default();
        let mods = self.held_keys.modifiers();
        for (held, flag) in [
            (self.mouse_left_down, si::LEFT_HELD),
            (self.mouse_right_down, si::RIGHT_HELD),
            (mods.alt, si::ALT),
            (mods.ctrl, si::CONTROL),
            (mods.shift, si::SHIFT),
            (repeat, 0x2f),
        ] {
            if held {
                flags.set(flag);
            }
        }
        let mut held = [0u16; 64];
        let mut held_len = 0;
        for id in ControlAction::ALL
            .iter()
            .filter(|&&a| self.controls.is_held(a, &self.held_keys))
            .filter_map(|a| a.engine_id())
        {
            if held_len < held.len() {
                held[held_len] = id;
                held_len += 1;
            }
        }
        let record = crate::local_input::engine_action(flags, &held[..held_len]);
        self.selection_machine.presets.key_event(
            key,
            [record.flags[0], record.flags[1]],
            actions.iter().filter_map(|a| a.preset_index()),
        );
    }

    pub(super) fn toggle_status_bar(&mut self) {
        let Some(shown) = self
            .hud
            .as_mut()
            .map(|hud| toggle_status_bar(hud, &VIEW_BARS))
        else {
            return;
        };
        crate::interface_config::remember_status_bar(shown);
        info!("Status bar {}", if shown { "shown" } else { "hidden" });
    }

    pub(super) fn toggle_control_bar(&mut self) {
        let Some(shown) = self
            .hud
            .as_mut()
            .and_then(|hud| toggle_control_bar(hud, &VIEW_BARS))
        else {
            return;
        };
        crate::interface_config::remember_control_bar(shown);
        info!("Control bar {}", if shown { "shown" } else { "hidden" });
    }

    pub(in crate::app) fn net_coop_host(&self) -> bool {
        let (Some(net), w) = (self.net.as_ref(), &self.sim.engine) else {
            return false;
        };
        crate::game_speed::coop_host_may_send(
            net.is_host(),
            self.sim.game_option_flags(),
            w.formation_globals.gameplay_version,
            w.local_team(),
        )
    }

    pub(in crate::app) fn queue_system_command(&mut self, kind: u8, word: i16) {
        let [hi, lo] = word.to_be_bytes();
        let packet = mandrake_rec::CommandPacket::parse(0, 0xff, kind, &[hi, lo, 0, 0]);
        info!(
            "net: the coop host's {} {word} at tick {}",
            if kind == mandrake_sim::net_game::PAUSE {
                "pause"
            } else {
                "game speed"
            },
            self.sim.current_tick
        );
        self.sim
            .local_commands
            .push(mandrake_sim::QueuedCommand::Packet(packet));
    }

    pub(super) fn adjust_game_speed(&mut self, faster: bool, shift: bool) {
        if self.net.is_some() {
            if !self.net_coop_host() {
                return;
            }
            let Some(index) = self.game_speed.adjust_as_coop_host(faster, shift) else {
                return;
            };
            info!("Game speed: index {index} requested");
            let polls = self.game_speed.polls();
            if let Some(hud) = self.hud.as_mut() {
                hud.show_speed_popup(index, polls);
            }
            self.queue_system_command(mandrake_sim::net_game::GAME_SPEED, index);
            return;
        }
        let speed = &mut self.game_speed;
        let Some(index) = speed.adjust(faster, shift) else {
            return;
        };
        let (value, polls) = (speed.speed(), speed.polls());
        info!("Game speed: {value}/256 (index {index})");
        crate::crash_report::set_pause_and_speed(self.sim_paused, Some(f32::from(value) / 256.0));
        if let Some(hud) = self.hud.as_mut() {
            hud.show_speed_popup(index, polls);
        }
    }

    pub(super) fn adjust_night_brightness(&mut self, delta: i16) {
        let next = self.lighting.step_night_brightness(delta);
        self.night_brightness_override = Some(next);
        self.dev_console.registry.sync_live(
            "display.night_brightness",
            crate::dev_console::CvarValue::Int(i32::from(next)),
        );
        let msg = crate::lighting::night_brightness_hud_message(next, self.lighting.enabled);
        info!("{msg}");
        if let Some(hud) = self.hud.as_mut() {
            let now = media::local_time(self.sim.current_tick);
            hud.console_lines.cputs_transient(
                crate::lighting::NIGHT_BRIGHTNESS_HUD_PREFIX,
                msg.as_bytes(),
                now,
            );
        }
        if let Some(path) = self.settings_path.as_deref()
            && let Err(e) = crate::settings::save_night_brightness(path, next)
        {
            tracing::warn!("night_brightness: failed saving to {}: {e}", path.display());
        }
    }

    pub(crate) fn dispatch_press(&mut self, action: ControlAction, shift: bool) {
        if self.preset_mode_skips_keys()
            && matches!(
                action,
                ControlAction::RotatePreset
                    | ControlAction::ClearPreset
                    | ControlAction::SelectAll
                    | ControlAction::CenterSelection
                    | ControlAction::StopUnits
                    | ControlAction::ScatterUnits
                    | ControlAction::RetreatUnits
                    | ControlAction::SpecialAbility
                    | ControlAction::Taunt
                    | ControlAction::ChatMessage
                    | ControlAction::DetachUnits
                    | ControlAction::FormBreakAlliance
                    | ControlAction::Inventory
            )
        {
            return;
        }
        match action {
            ControlAction::ZoomIn | ControlAction::ZoomOut
                if shift && !self.freecam.active && !self.camera_control.user_camera_locked() =>
            {
                self.disengage_auto_camera();
                self.observer
                    .cycle_zoom_preset(action == ControlAction::ZoomIn);
            }
            ControlAction::ZoomIn | ControlAction::ZoomOut => {}
            ControlAction::ShowScores if self.is_spectator() => {
                self.scores.toggle();
                if let Some(b) = self.broadcast_hud.as_mut() {
                    b.state.scores_toggled = self.scores.toggled;
                }
            }
            _ if action.is_held_only() => {}
            ControlAction::Quit | ControlAction::ToggleFullscreen => {}
            ControlAction::Screenshot => self.screenshot_requested = true,
            ControlAction::ToggleFpsDisplay => {
                if let Some(hud) = self.hud.as_mut() {
                    hud.fps.toggle();
                }
            }
            ControlAction::Quicksave if self.session_map => {
                let held = self.held_keys.modifiers();
                if !shift && !held.shift && !held.ctrl {
                    self.dialog_ask = Some(DialogAsk::Quicksave);
                }
            }
            ControlAction::Quicksave => {}
            ControlAction::ToggleStatusBar => self.toggle_status_bar(),
            ControlAction::ToggleControlBar => self.toggle_control_bar(),
            ControlAction::ToggleScores => {
                self.scores.toggle();
                if let Some(b) = self.broadcast_hud.as_mut() {
                    b.state.scores_toggled = self.scores.toggled;
                }
            }
            ControlAction::ToggleAutoCamera => {
                self.toggle_auto_camera();
            }
            ControlAction::ToggleReplayHud => {
                if self.is_spectator() {
                    let clean_obs = shift || self.held_keys.modifiers().shift;
                    self.toggle_broadcast_hud(clean_obs);
                } else {
                    self.toggle_replay_hud();
                }
            }
            ControlAction::DarkenLighting => {
                self.adjust_night_brightness(-crate::lighting::NIGHT_BRIGHTNESS_STEP);
            }
            ControlAction::BrightenLighting => {
                self.adjust_night_brightness(crate::lighting::NIGHT_BRIGHTNESS_STEP);
            }
            ControlAction::GameSpeedDown => self.adjust_game_speed(false, shift),
            ControlAction::GameSpeedUp => self.adjust_game_speed(true, shift),
            ControlAction::PauseGame if self.session_map => {
                self.dialog_ask = Some(DialogAsk::Pause);
            }
            ControlAction::PauseGame if self.own_pause.is_some() => self.open_own_pause(),
            ControlAction::PauseGame => {
                self.sim_paused = !self.sim_paused;
                self.sync_freecam_cursor();
                crate::crash_report::set_pause_and_speed(
                    self.sim_paused,
                    Some(f32::from(self.game_speed.speed()) / 256.0),
                );
                info!(
                    "Game {}",
                    if self.sim_paused { "PAUSED" } else { "RESUMED" }
                );
            }
            ControlAction::OverheadMap => {
                match self.hud.as_mut().and_then(|h| {
                    h.push(
                        hud::BarId::Status,
                        mandrake_tag::hud::status_item::OVERHEAD_MAP,
                    )
                }) {
                    Some(event) => self.hud_event(event),
                    None => {
                        self.not_implemented.report("action overhead_map");
                    }
                }
            }
            ControlAction::ClearSelection => self.set_selection(Vec::new()),
            ControlAction::SelectAll => self.select_all(),
            ControlAction::CenterSelection => {
                if !self
                    .controls
                    .is_held(ControlAction::CenterSelection, &self.held_keys)
                {
                    self.center_selection(false);
                }
            }
            ControlAction::RotatePreset => {
                let selection = self.selected_unit_ids.clone();
                let p = self.preset_poll(0);
                let effects = self.selection_machine.presets.rotate_press(
                    &self.sim.engine,
                    shift,
                    &selection,
                    p,
                );
                self.preset_effects(effects);
            }
            ControlAction::ClearPreset => {
                let look = self.selection_machine.looking();
                let selection = self.selected_unit_ids.clone();
                let effects =
                    self.selection_machine
                        .presets
                        .clear_press(&self.sim.engine, &selection, look);
                self.preset_effects(effects);
            }
            ControlAction::StopUnits => {
                if !self.is_observer_readonly() {
                    self.bar_action(
                        command_bar::BarAction::General(command_bar::GENERAL_STOP),
                        shift,
                    );
                }
            }
            ControlAction::ScatterUnits | ControlAction::RetreatUnits => {
                if !self.is_observer_readonly() {
                    self.bar_action(
                        command_bar::BarAction::General(command_bar::GENERAL_SCATTER),
                        shift,
                    );
                }
            }
            ControlAction::SpecialAbility => {
                if !self.is_observer_readonly() {
                    self.bar_action(command_bar::BarAction::Special, shift);
                }
            }
            ControlAction::Taunt => {
                if !self.is_observer_readonly() {
                    self.bar_action(
                        command_bar::BarAction::General(command_bar::GENERAL_TAUNT),
                        shift,
                    );
                }
            }
            ControlAction::ChatMessage => {
                if !self.is_observer_readonly() {
                    let shift = shift || self.held_keys.modifiers().shift;
                    self.bar_action(command_bar::BarAction::Whisper, shift);
                }
            }
            ControlAction::DisplayChat => {}
            ControlAction::DetachUnits => {
                if !self.is_observer_readonly() {
                    self.detach_press();
                }
            }
            ControlAction::FormBreakAlliance => {
                if !self.is_observer_readonly() {
                    self.bar_action(command_bar::BarAction::Ally, shift);
                }
            }
            ControlAction::Inventory => {
                if !self.is_observer_readonly() {
                    self.inventory_press();
                }
            }
            other => {
                if let Some(number) = other.preset_index() {
                    if self.is_spectator() && number < 9 {
                        self.focus_spectator_team_slot(number);
                    } else if !self.is_observer_readonly() {
                        self.number_press(number, shift);
                    }
                } else {
                    self.not_implemented
                        .report(&format!("action {}", other.config_name()));
                }
            }
        }
    }

    pub(super) fn preset_mode_skips_keys(&self) -> bool {
        self.selection_mode() == command_bar::SELECTION_MODE_PRESET
            && !self.controls.options.alternate_preset_recall
    }

    pub(in crate::app) fn selection_mode(&self) -> i16 {
        self.hud
            .as_ref()
            .map_or(command_bar::SELECTION_MODE_NORMAL, |h| {
                h.console.selection_mode
            })
    }

    pub(super) fn preset_poll(&self, elapsed: i32) -> crate::local_input::PresetPoll {
        crate::local_input::PresetPoll {
            elapsed,
            recall_held: self
                .controls
                .is_held(ControlAction::RecallSetPreset, &self.held_keys),
            number: ControlAction::PRESET_SELECTIONS
                .iter()
                .position(|&a| self.controls.is_held(a, &self.held_keys)),
            mode: self.selection_mode(),
            alternate: self.controls.options.alternate_preset_recall,
            mouse_busy: false,
            selection_empty: self.selected_unit_ids.is_empty(),
            look: self.selection_machine.looking(),
            replay: self.is_observer_readonly() || self.sim.engine.mode == 0,
        }
    }

    pub(super) fn wheel_poll(&mut self, reached: bool) {
        let skipped = self.preset_mode_skips_keys();
        let look = self.selection_machine.looking();
        let effects = if reached && !skipped {
            self.selection_machine.presets.wheel_poll(
                &self.sim.engine,
                &self.selected_unit_ids,
                look,
            )
        } else {
            self.selection_machine.presets.drop_wheel();
            Vec::new()
        };
        if !effects.is_empty() {
            self.preset_effects(effects);
        }
    }

    pub(super) fn number_press(&mut self, number: usize, shift: bool) {
        if self.selection_machine.state() != selection_input::State::Idle
            && (self.mouse_left_down || self.mouse_right_down)
        {
            return;
        }
        if self.detach_number(number, shift) {
            return;
        }
        if self.inventory_number(number, shift) {
            return;
        }
        let p = self.preset_poll(0);
        let effects = self
            .selection_machine
            .presets
            .number_press(number, shift, p);
        self.preset_effects(effects);
    }

    pub(super) fn preset_effects(&mut self, effects: Vec<crate::local_input::PresetEffect>) {
        use crate::local_input::PresetEffect as E;
        for effect in effects {
            info!("Number keys: {effect:?}");
            match effect {
                E::Formation {
                    formation,
                    in_place,
                } => {
                    if !self.is_observer_readonly() {
                        self.bar_action(command_bar::BarAction::Formation(formation), in_place);
                    }
                }
                E::Recall { preset, toggle } => {
                    let mut selection = self.selected_unit_ids.clone();
                    {
                        let w = &self.sim.engine;
                        self.selection_machine
                            .presets
                            .recall(w, preset, toggle, &mut selection);
                    }
                    if !toggle {
                        self.selection_machine.stop_looking();
                        if let Some(h) = self.hud.as_mut() {
                            h.console.clear();
                        }
                    }
                    if !toggle || selection != self.selected_unit_ids {
                        self.clear_local_order_marks(false);
                    }
                    self.set_selection(selection);
                }
                E::Create { preset } => {
                    let polls = self.game_speed.polls();
                    if let (Some(h), w) = (self.hud.as_mut(), &self.sim.engine) {
                        h.show_preset_popup(w, &self.selected_unit_ids, preset, polls);
                    }
                    let c = self
                        .selection_machine
                        .presets
                        .create(preset, &self.selected_unit_ids);
                    info!("Preset selection command: {c:?}");
                }
                E::SelectNothing => {
                    self.selection_machine.stop_looking();
                    self.clear_local_order_marks(true);
                    self.set_selection(Vec::new());
                }
                E::Center { in_view_test } => self.center_selection(in_view_test),
                E::ClearSprites => self.clear_local_order_marks(false),
                E::EnterMode(mode) => {
                    let alternate = self.controls.options.alternate_preset_recall;
                    if let Some(h) = self.hud.as_mut() {
                        let (left, right) = h
                            .prompt_tags()
                            .map(|t| t.preset_mode_prompts(mode, alternate))
                            .unwrap_or_default();
                        h.console.set(&left, &right, mode);
                    }
                }
                E::ExitMode => {
                    if let Some(h) = self.hud.as_mut() {
                        h.console.clear();
                    }
                }
                E::AllyPick { number, shift } => {
                    if self.is_observer_readonly() {
                        self.ally_menu_close();
                        continue;
                    }
                    let team =
                        command_bar::ally_pick(&mut self.sim, self.hud.as_mut(), number, shift);
                    if team.is_some() {
                        self.ally_menu_close();
                    }
                    info!("Ally: number {number} picks team {team:?}");
                }
            }
        }
    }

    pub(crate) fn chat_typing(&self) -> bool {
        self.hud.as_ref().is_some_and(|h| h.console.input.typing())
    }

    pub(super) fn apply_volume_adjustment(&mut self, down: bool, up: bool, shift: bool) {
        let now_ms = self.machine_clock.elapsed().as_millis() as u32;
        let current = self
            .audio
            .as_ref()
            .map_or(0.0, audio_out::AudioLink::master_volume);
        let Some(adj) = self.volume_adjust.update(down, up, shift, current, now_ms) else {
            return;
        };
        let feedback = if let Some(audio) = self.audio.as_ref() {
            audio.set_master_volume(adj.volume);
            Some(adj)
        } else {
            None
        };
        if let Some(hud) = self.hud.as_mut() {
            let list = hud
                .tags_lookup()
                .get(
                    mandrake_common::FourCC(*b"stli"),
                    audio_out::VOLUME_STRINGS_ID,
                )
                .map(|d| crate::unit_info::string_list(&d));
            let (title, value) = audio_out::volume_feedback_parts(list.as_deref(), feedback);
            let mut prefix = Vec::with_capacity(title.len() + 2);
            prefix.extend_from_slice(&title);
            prefix.extend_from_slice(b": ");
            let mut line = Vec::with_capacity(prefix.len() + value.len());
            line.extend_from_slice(&prefix);
            line.extend_from_slice(&value);
            let now = media::local_time(self.sim.current_tick);
            hud.console_lines.cputs_transient(&prefix, &line, now);
        }
    }

    pub(crate) fn poll_volume_adjustment(&mut self) {
        let (down, up, shift) = if self.dialog_volume_keys.0 || self.dialog_volume_keys.1 {
            self.dialog_volume_keys
        } else {
            (
                self.held_keys.is_down(audio_out::VOLUME_DOWN_KEY),
                self.held_keys.is_down(audio_out::VOLUME_UP_KEY),
                self.held_keys.is_down(MythKey::SHIFT),
            )
        };
        self.apply_volume_adjustment(down, up, shift);
    }

    pub(super) fn typing_key_myth(
        &mut self,
        key: Option<MythKey>,
        text: Option<&str>,
        repeat: bool,
    ) {
        if let Some(k) =
            key.filter(|&k| k == audio_out::VOLUME_DOWN_KEY || k == audio_out::VOLUME_UP_KEY)
        {
            self.held_keys.press(k);
            if !repeat {
                self.poll_volume_adjustment();
            }
            return;
        }
        if key == Some(MythKey(0)) && !repeat {
            self.dispatch_press(ControlAction::PauseGame, false);
            return;
        }
        if let Some(key) = key {
            if !repeat && key.0 == view_selection::state::CAPS_LOCK_KEY as u8 {
                self.caps_lock_key.press();
            }
            let backlog = self
                .controls
                .bindings(ControlAction::DisplayChat)
                .iter()
                .any(|b| b.key == key);
            let camera = ControlAction::ALL
                .iter()
                .filter(|a| a.is_held_only())
                .any(|&a| self.controls.bindings(a).iter().any(|b| b.key == key));
            if key == MythKey::SHIFT || (backlog && !camera) {
                self.held_keys.press(key);
            }
            self.update_display_chat((!repeat).then_some(key));
        }
        self.chat_key_myth(key, text);
    }

    pub(super) fn update_display_chat(&mut self, pressed: Option<MythKey>) {
        let held = self
            .controls
            .is_held(ControlAction::DisplayChat, &self.held_keys);
        let shift_up = pressed.is_some_and(|k| k == UP_ARROW) && self.held_keys.modifiers().shift;
        let caps = self.caps_lock_key.is_down()
            && self.controls.options.caps_lock == crate::controls::CapsLock::ChatBacklog;
        if let Some(hud) = self.hud.as_mut() {
            hud.display_chat_action(held, shift_up, caps);
        }
    }

    pub(super) fn chat_key_myth(&mut self, key: Option<MythKey>, text: Option<&str>) {
        let Some(key) = key else {
            return;
        };
        let ch = text
            .map(str::as_bytes)
            .filter(|b| b.len() == 1 && (0x20..0x7f).contains(&b[0]))
            .map(|b| b[0]);
        let now = media::local_time(self.sim.current_tick);
        let Some(hud) = self.hud.as_mut() else {
            return;
        };
        let mut input = hud.console.input.clone();
        input.key(key.0, ch, |t| hud.chat_input_fits(t), now);
        if input != hud.console.input {
            hud.console.input = input;
            hud.console.input_changed();
        }
        if !hud.console.input.typing() {
            self.chat_end();
        }
    }

    pub(super) fn chat_click(&mut self) {
        if !self.chat_typing() {
            return;
        }
        if let Some(hud) = self.hud.as_mut() {
            hud.console.input.click();
        }
        self.chat_end();
    }

    pub(super) fn chat_end(&mut self) {
        let now = media::local_time(self.sim.current_tick);
        let readonly = self.is_observer_readonly();
        let Some(hud) = self.hud.as_mut() else {
            return;
        };
        let mode = hud.console.selection_mode;
        let entered = hud.console.input.state == crate::console::InputState::Entered;
        let text = std::mem::take(&mut hud.console.input.text);
        hud.console.clear();
        if !readonly
            && entered
            && matches!(
                mode,
                command_bar::CHAT_MODE_TEAM | command_bar::CHAT_MODE_ALL
            )
            && !text.is_empty()
        {
            let team = mode == command_bar::CHAT_MODE_TEAM;
            let data = command_bar::chat_command_data(team, &text);
            info!(
                "net: chat {} \"{}\" at tick {}",
                if team { "to the team" } else { "to everyone" },
                String::from_utf8_lossy(&text),
                self.sim.current_tick
            );
            self.sim
                .local_commands
                .push(mandrake_sim::QueuedCommand::Packet(
                    mandrake_rec::CommandPacket::parse(0, 0xff, command_bar::CHAT_COMMAND, &data),
                ));
        }
        self.local_sprites
            .remove_local_sprites(move_marker::RemoveMode::ClearUnlessTimed, now);
        self.sync_freecam_cursor();
    }

    pub(super) fn bar_action(&mut self, action: command_bar::BarAction, shift: bool) {
        if self.is_observer_readonly() {
            return;
        }
        let selection = self.selected_unit_ids.clone();
        let now = media::local_time(self.sim.current_tick);
        let outcome = command_bar::run_bar_action(
            action,
            shift,
            &selection,
            self.selection_machine.looking(),
            &mut self.sim,
            self.hud.as_mut(),
            &mut self.local_sprites,
            &mut self.interface.order_hide,
            now,
        );
        match outcome {
            command_bar::BarOutcome::NotPorted(what) => {
                self.not_implemented.report(what);
            }
            command_bar::BarOutcome::FormationMove(c) => {
                if let Err(e) = move_marker::make_markers(
                    &mut self.local_sprites,
                    &self.sim,
                    &c.unit_ids,
                    c.header,
                    &c.points,
                    move_marker::MarkerKind::Order,
                ) {
                    tracing::warn!("Move markers not made ({e})");
                }
                self.local_sprites
                    .remove_local_sprites(move_marker::RemoveMode::StartTimer, now);
                self.play_unit_voices(&selection, mandrake_tag::MonsterSoundType::MOVE_ORDER);
                command_bar::bar_tail(
                    &mut self.sim,
                    self.hud.as_mut(),
                    &mut self.local_sprites,
                    &mut self.interface.order_hide,
                    &selection,
                    now,
                );
                self.walking_orders.extend(selection.iter().copied());
                info!("Formation movement for {} unit(s): {c:?}", selection.len());
            }
            command_bar::BarOutcome::AllyMode => {
                self.ally_menu_open();
                info!("{action:?} for {} unit(s): AllyMode", selection.len());
            }
            outcome => info!("{action:?} for {} unit(s): {outcome:?}", selection.len()),
        }
        self.sync_freecam_cursor();
    }
}
