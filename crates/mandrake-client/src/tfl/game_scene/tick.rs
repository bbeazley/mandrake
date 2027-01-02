use crate::app::shell_game::LoadFlow;
use crate::clock::Instant;
use crate::controls::ControlAction;
use crate::tfl_game::TflReplay;
use crate::tfl_hud::{TflHud, TflHudView};
use crate::tfl_sound;
use crate::ui_scale::UiScale;
use mandrake_view::camera::ObserverController;
use tracing::debug;

use super::super::input::{ObmoCamera, press_actions, track};
use super::super::scene::TflScene;
use super::super::shell::TflApp;
use super::{GameView, TICK, catch_up_from, net_news, selection_rules, steps_on};

pub(in crate::tfl) fn sound_log_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("M2_TFL_SOUND_LOG").is_some())
}

#[allow(clippy::too_many_arguments)]
pub(in crate::tfl) fn play_sounds(
    sound: &mut tfl_sound::TflLevelSound,
    map: &crate::tfl_map::TflMap,
    scene: Option<&mut TflScene>,
    replay: &mut Option<TflReplay>,
    observer: &ObserverController,
    stepped: u32,
    voices: Vec<mandrake_tfl_sim::SoundEvent>,
    hud: Option<&mut TflHud>,
) {
    let log = sound_log_enabled();
    if log {
        for v in &voices {
            if let mandrake_tfl_sim::SoundKind::MonsterVoice(kind) = v.kind {
                tracing::debug!(
                    "TFL voice: tick {}: kind {kind} {:?} by object {:?}",
                    v.tick,
                    v.sound,
                    v.object
                );
            }
        }
    }
    let mut events = voices;
    events.extend(
        replay
            .as_mut()
            .map(TflReplay::take_sound_events)
            .unwrap_or_default(),
    );
    let news = replay
        .as_mut()
        .and_then(TflReplay::sim_mut)
        .map(|sim| (sim.tick, crate::tfl_net::interface_news(sim)));
    let mut hud = hud;
    if let (Some((tick, news)), Some(hud)) = (news.as_ref(), hud.as_deref_mut()) {
        for sketch in &news.sketches {
            if hud.sketch(sketch.flags, &sketch.points) {
                events.push(crate::tfl_net::game_sound(
                    *tick,
                    crate::tfl_net::SKETCH_SOUND_SITE,
                    crate::tfl_net::SKETCH_SOUND,
                ));
            }
        }
    }
    let cells = (
        map.tfl_mesh.cell_width as i32,
        map.tfl_mesh.cell_height as i32,
    );
    let view = TflHudView::of_observer(observer.origin, observer.yaw, cells);
    let height = (observer.origin[1] * crate::tfl_objects::WORLD_PER_RENDER_UNIT) as i32;
    let listener = sound.listener([view.observer.0, view.observer.1, height], view.facing);
    let local = scene.map(TflScene::take_local_sounds).unwrap_or_default();
    sound.set_observer(replay.as_ref().is_some_and(TflReplay::observer));
    sound.tick_with_local(
        &events,
        &local,
        replay.as_ref().and_then(TflReplay::sim),
        &map.archive,
        &listener,
        stepped,
    );
    let captions = sound.take_captions();
    if let Some(hud) = hud {
        for text in &captions {
            hud.print(text);
        }
        for chat in news.iter().flat_map(|(_, n)| &n.chats) {
            hud.chat(chat.player, &chat.text);
        }
    }
    for p in sound.take_played() {
        if log {
            tracing::debug!(
                "TFL sound: tick {}: {} on channel {} at {:?}, listener {:?}, volume {:#x} attenuated {:#x} left {:#x} right {:#x}",
                p.tick,
                p.sound,
                p.channel,
                p.location.map(|w| (w.x, w.y)),
                (listener.location.x, listener.location.y, listener.facing),
                p.volumes.volume,
                p.volumes.attenuated,
                p.volumes.left,
                p.volumes.right
            );
        }
    }
}

fn toggle_object_tracking(game: &mut GameView) {
    let Some(sim) = game.replay.as_mut().and_then(TflReplay::sim_mut) else {
        return;
    };
    let on = sim.camera_control_flags & crate::camera_control::FLAG_TRACK == 0;
    sim.camera_control_flags ^= crate::camera_control::FLAG_TRACK;
    let list = game
        .map
        .tag(b"stli", mandrake_common::FourCC(*b"inct"))
        .and_then(|d| {
            mandrake_tag::tfl::TflStringList::from_tag(mandrake_common::FourCC(*b"stli"), 1, &d)
                .ok()
        })
        .map(|l| l.strings)
        .unwrap_or_default();
    let get = |i: usize| list.get(i).cloned().unwrap_or_default();
    let mut text = get(0);
    text.push(b' ');
    text.extend(get(if on { 1 } else { 2 }));
    println!(
        "TFL game: object tracking {} at tick {}: {:?}",
        if on { "on" } else { "off" },
        sim.tick,
        String::from_utf8_lossy(&text)
    );
    if let Some(hud) = game.hud.as_mut() {
        hud.print(&text);
    }
}

fn update_hud_after_tick(game: &mut GameView) {
    let Some(hud) = game.hud.as_mut() else {
        return;
    };
    let sim = match game.live.as_ref() {
        Some(live) => game
            .replay
            .as_ref()
            .and_then(TflReplay::sim)
            .map(|s| (live.game.tick(), s)),
        None => game
            .replay
            .as_ref()
            .and_then(|r| r.sim().map(|s| (r.tick(), s))),
    };
    let view = sim.map_or_else(crate::world_view::WorldView::default, |(t, s)| {
        crate::world_view::tfl::interface_view(s, t)
    });
    if let Some((_, s)) = sim {
        hud.set_local_team_eliminated(crate::tfl_hud::local_team_eliminated(s));
    }
    hud.update_owned(view);
    if let Some((_, s)) = sim {
        hud.update_scores(s);
    }
}

impl TflApp {
    pub(in crate::tfl) fn tick(&mut self) {
        let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::TflTick);
        self.quit_frame();
        let now = Instant::now();
        let mut ticks = 0;
        let held = !matches!(self.load, LoadFlow::Idle);
        let Some(was_seeking) = self.game.as_ref().map(|g| !held && g.is_replay_seeking()) else {
            return;
        };
        self.last_tick = catch_up_from(self.last_tick, now);
        while !held && now.duration_since(self.last_tick) >= TICK {
            if self.step_single_tick(was_seeking) {
                self.last_tick += TICK;
                ticks += 1;
                if let Some(game) = self.game.as_mut() {
                    game.world += 1;
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(spectator) = self.game.as_mut().and_then(|g| g.spectator.as_mut()) {
                spectator.poll_and_queue();
            }
            if self.check_tfl_spectator_next_match() {
                return;
            }
        }
        let Some(game) = self.game.as_mut() else {
            return;
        };
        if let Some(net) = game.live.as_mut().and_then(|l| l.game.net_mut()) {
            if ticks == 0 {
                let frame = net.frame(&mut game.replay, 0);
                let mut sounds = Vec::new();
                net_news(net, frame, game.hud.as_mut(), &mut sounds);
            }
            if net.host_gone && self.menus.is_none() {
                self.exit = true;
            }
        }
        let frame_now = if !held && game.is_replay_seeking() {
            game.step_replay_seek_budgeted();
            let after = Instant::now();
            self.last_tick = after;
            after
        } else {
            now
        };
        game.step_auto_camera(frame_now);
        game.place_camera();
        game.begin_frame(
            frame_now.duration_since(self.last_tick),
            self.started.elapsed().as_millis() as u32,
        );
    }

    fn step_single_tick(&mut self, was_seeking: bool) -> bool {
        let (cleared, locked) = self.step_camera_and_input();
        let Some(game) = self.game.as_mut() else {
            return true;
        };
        let before = game
            .replay
            .as_ref()
            .filter(|_| game.interp.smooth)
            .map(|r| {
                let history = game
                    .scene
                    .as_ref()
                    .and_then(|s| s.cached_live_history(r))
                    .cloned()
                    .unwrap_or_else(|| crate::world_view::tfl::history(r));
                (r.tick(), history)
            });
        let ui = self.ui.unwrap_or_else(|| {
            UiScale::new(
                crate::ui_scale::UiScaleMode::Native,
                self.size.0,
                self.size.1,
            )
        });
        let live_history = before.as_ref().map(|(_, h)| h);
        if game.live.is_some() {
            self.step_live_sim(ui, cleared, locked, live_history);
        } else if cfg!(not(target_arch = "wasm32")) && game.spectator_status().is_some() {
            #[cfg(not(target_arch = "wasm32"))]
            if !self.step_spectator_sim(ui, cleared, locked, live_history) {
                return false;
            }
        } else if game.replay.is_some()
            && !self.step_film_sim(ui, cleared, locked, live_history, was_seeking)
        {
            return false;
        }
        let Some(game) = self.game.as_mut() else {
            return true;
        };
        if let (Some((tick, objects)), Some(r)) = (before, game.replay.as_mut())
            && r.tick() != tick
        {
            r.record_history(objects);
        }
        update_hud_after_tick(game);
        true
    }

    fn step_camera_and_input(&mut self) -> (bool, bool) {
        let Some(game) = self.game.as_mut() else {
            return (false, false);
        };
        if game.live.is_some()
            && let Some(sim) = game.replay.as_mut().and_then(TflReplay::sim_mut)
        {
            let cells = (
                game.map.tfl_mesh.cell_width as i32,
                game.map.tfl_mesh.cell_height as i32,
            );
            game.obmo.consume(sim, &game.observer, cells);
        }
        let flags = ObmoCamera::flags(game.replay.as_ref(), game.live.is_some());
        let locked = crate::camera_control::user_camera_locked_by(flags);
        let edge = if locked || game.modal() || self.dev_console.is_open() {
            Default::default()
        } else {
            crate::controls::tfl::edge_scroll(
                self.mouse.map(|(x, y)| (x as f32, y as f32)),
                self.size,
                &self.controls.options,
                game.live
                    .as_ref()
                    .map_or(game.film.mouse.left, |l| l.mouse.left),
            )
        };
        let edge_actions = crate::controls::tfl::edge_actions(&edge);
        let mut axes = crate::controls::sum_axes(&[self.controls.keyboard_axes(&self.keys), edge]);
        let keys = &self.keys;
        let key = game.typed.poll(|k| keys.is_down(k));
        if key == 0x0c {
            toggle_object_tracking(game);
        }
        let cleared = if !locked && !game.modal() {
            self.held_actions.clear();
            self.held_actions.extend(
                ControlAction::ALL
                    .iter()
                    .filter(|&&a| {
                        a != ControlAction::OverheadMap && self.controls.is_held(a, &self.keys)
                    })
                    .chain(&edge_actions)
                    .filter_map(|a| a.engine_id()),
            );
            game.sniff_poll_with(&mut self.held_actions, key)
        } else {
            let presses = std::mem::take(&mut game.presses);
            press_actions(game, presses);
            false
        };
        if cleared || locked {
            axes = Default::default();
        }
        if locked {
            let tick = game.replay.as_ref().map_or(0, TflReplay::tick);
            let after = game
                .obmo
                .control(flags, &mut game.observer, &game.map, tick);
            if after != flags
                && let Some(sim) = game.replay.as_mut().and_then(TflReplay::sim_mut)
            {
                sim.camera_control_flags = after;
            }
            use crate::camera_control::{FLAG_MOVE, FLAG_TRACK};
            if after & FLAG_TRACK != 0
                && after & FLAG_MOVE == 0
                && let Some(sim) = game.replay.as_ref().and_then(TflReplay::sim)
            {
                let speed = if game.paused {
                    0
                } else {
                    i32::from(game.speed.speed())
                };
                game.obmo
                    .track_poll(sim, speed, &mut game.observer, &game.map, &mut axes);
            }
        }
        let wheel = self.wheel.tick(self.controls.options.mouse_wheel);
        if !locked {
            axes = crate::controls::sum_axes(&[axes, wheel]);
        }
        game.step_observer(axes, self.keys.modifiers().shift);
        if edge != Default::default() {
            debug!(
                "TFL edge scroll: forward {} left {} -> observer origin {:?} yaw {}",
                edge.forward, edge.left, game.observer.origin, game.observer.yaw
            );
        }
        game.place_camera();
        (cleared, locked)
    }

    fn step_live_sim(
        &mut self,
        ui: UiScale,
        cleared: bool,
        locked: bool,
        live_history: Option<&crate::world_view::tfl::ObjectHistory>,
    ) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        if let Some(live) = game.live.as_mut() {
            live.mouse.attack_ground = self
                .controls
                .is_held(ControlAction::AttackGround, &self.keys);
            live.mouse.recall_preset = self
                .controls
                .is_held(ControlAction::RecallSetPreset, &self.keys);
            live.mouse.number = ControlAction::PRESET_SELECTIONS
                .iter()
                .position(|&a| self.controls.is_held(a, &self.keys));
            Self::sync_common_mouse(&mut live.mouse, &self.controls, &self.keys);
            let options = &self.controls.options;
            live.selection.alternate_recall = options.alternate_preset_recall;
            live.selection.machine.modern_mouse_controls = options.modern_mouse_controls;
            live.selection.machine.left_drag_bands = options.left_click_doesnt_gesture;
            live.selection.machine.alternate_unit_selection = options.alternate_unit_selection;
            live.selection.machine.right_click =
                crate::app::input::right_click_mode(options.right_click);
        }
        Self::live_tick_with(game, self.size, ui, cleared, locked, live_history);
        track(game);
        if let Some(sim) = game.replay.as_mut().and_then(TflReplay::sim_mut) {
            game.obmo.consume(
                sim,
                &game.observer,
                (
                    game.map.tfl_mesh.cell_width as i32,
                    game.map.tfl_mesh.cell_height as i32,
                ),
            );
        }
    }

    fn step_film_sim(
        &mut self,
        ui: UiScale,
        cleared: bool,
        locked: bool,
        live_history: Option<&crate::world_view::tfl::ObjectHistory>,
        was_seeking: bool,
    ) -> bool {
        let Some(game) = self.game.as_mut() else {
            return true;
        };
        Self::sync_common_mouse(&mut game.film.mouse, &self.controls, &self.keys);
        Self::film_poll_with(
            game,
            self.size,
            ui,
            || selection_rules(&self.args),
            cleared,
            locked,
            live_history,
        );
        let Some(r) = game.replay.as_mut() else {
            return false;
        };
        if let Some(hud) = game.hud.as_ref() {
            r.set_overhead_map_state(hud.map_state());
        }
        let mut stepped = 0;
        if !was_seeking && !game.is_replay_seeking() {
            let paused = game.paused || game.overlays.quit.is_some();
            let steps = game.speed.advance(1, paused);
            for _ in 0..steps {
                let ok = game
                    .replay
                    .as_mut()
                    .is_some_and(|r| steps_on(Some(r), game.film.end_tick) && r.step());
                if !ok {
                    break;
                }
                game.record_tfl_kills();
                game.maybe_capture_tfl_checkpoint();
                stepped += 1;
            }
            track(game);
        }
        if let (Some(film), Some(sim)) = (
            game.film.ui.as_mut(),
            game.replay.as_ref().and_then(TflReplay::sim),
        ) {
            film.selection.forget_removed(sim);
            if let Some(hud) = game.hud.as_mut() {
                hud.update_selection(
                    sim,
                    &film.selection.selected,
                    crate::tfl_hud_selection::Viewer::FILM,
                );
            }
        }
        if !was_seeking && !game.is_replay_seeking() {
            let Some(r) = game.replay.as_mut() else {
                return false;
            };
            let sound = game.film.sound.get_or_insert_with(|| {
                let sources = r
                    .sim()
                    .map(|s| s.sound_sources().to_vec())
                    .unwrap_or_default();
                let link = self.audio.clone().filter(|_| !self.args.mute);
                let flags = crate::app::sound::sound_preference_flags(&self.args.archive);
                let sound = tfl_sound::TflLevelSound::open_with_config(
                    &game.map,
                    &sources,
                    link,
                    flags,
                    game.sound_rules,
                    self.args.sound_3d_enabled(),
                    self.args.reverb_mode(),
                );
                println!("TFL film: sound: {}", sound.summary());
                sound
            });
            play_sounds(
                sound,
                &game.map,
                game.scene.as_mut(),
                &mut game.replay,
                &game.observer,
                stepped,
                Vec::new(),
                game.hud.as_mut(),
            );
        }
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn step_spectator_sim(
        &mut self,
        ui: UiScale,
        cleared: bool,
        locked: bool,
        live_history: Option<&crate::world_view::tfl::ObjectHistory>,
    ) -> bool {
        let Some(game) = self.game.as_mut() else {
            return true;
        };
        Self::sync_common_mouse(&mut game.film.mouse, &self.controls, &self.keys);
        Self::film_poll_with(
            game,
            self.size,
            ui,
            || selection_rules(&self.args),
            cleared,
            locked,
            live_history,
        );
        let Some(spectator) = game.spectator.as_mut() else {
            return true;
        };
        spectator.poll_and_queue();
        if spectator.session.has_pending_match_start() {
            return true;
        }
        let steps = spectator.session.ticks_to_advance(1);
        let mut stepped = 0u32;
        if let Some(hud) = game.hud.as_ref()
            && let Some(r) = game.replay.as_mut()
        {
            r.set_overhead_map_state(hud.map_state());
        }
        for _ in 0..steps {
            let Some(r) = game.replay.as_mut() else {
                break;
            };
            if r.sim().is_some_and(mandrake_tfl_sim::TflSim::game_over) {
                break;
            }
            let Some(spectator) = game.spectator.as_mut() else {
                break;
            };
            let net = &mut spectator.net;
            if r.step_with(|sim| net.body(sim)).is_none() {
                break;
            }
            let tick = r.tick();
            spectator.session.note_sim_tick(tick);
            game.record_tfl_kills();
            stepped += 1;
        }
        if let Some(spectator) = game.spectator.as_mut() {
            let chats = spectator.net.take_chats();
            if let Some(hud) = game.hud.as_mut() {
                for chat in chats {
                    let _ = spectator.player_name(chat.player);
                    hud.chat(chat.player, &chat.text);
                }
            }
        }
        track(game);
        if let (Some(film), Some(sim)) = (
            game.film.ui.as_mut(),
            game.replay.as_ref().and_then(TflReplay::sim),
        ) {
            film.selection.forget_removed(sim);
            if let Some(hud) = game.hud.as_mut() {
                hud.update_selection(
                    sim,
                    &film.selection.selected,
                    crate::tfl_hud_selection::Viewer::FILM,
                );
            }
        }
        if let Some(r) = game.replay.as_mut() {
            let sound = game.film.sound.get_or_insert_with(|| {
                let sources = r
                    .sim()
                    .map(|s| s.sound_sources().to_vec())
                    .unwrap_or_default();
                let link = self.audio.clone().filter(|_| !self.args.mute);
                let flags = crate::app::sound::sound_preference_flags(&self.args.archive);
                tfl_sound::TflLevelSound::open_with_config(
                    &game.map,
                    &sources,
                    link,
                    flags,
                    game.sound_rules,
                    self.args.sound_3d_enabled(),
                    self.args.reverb_mode(),
                )
            });
            play_sounds(
                sound,
                &game.map,
                game.scene.as_mut(),
                &mut game.replay,
                &game.observer,
                stepped,
                Vec::new(),
                game.hud.as_mut(),
            );
        }
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn check_tfl_spectator_next_match(&mut self) -> bool {
        let ready = self
            .game
            .as_ref()
            .and_then(|g| g.spectator.as_ref())
            .is_some_and(|s| s.session.has_pending_match_start());
        if !ready {
            return false;
        }
        let Some(mut old_game) = self.game.take() else {
            return false;
        };
        let Some(mut spectator) = old_game.spectator.take() else {
            self.game = Some(old_game);
            return false;
        };
        let Some(match_start) = spectator.session.take_match_start() else {
            old_game.spectator = Some(spectator);
            self.game = Some(old_game);
            return false;
        };
        let game_dir = spectator.game_dir.clone();
        match crate::spectator::tfl::load_match(&game_dir, &match_start) {
            Ok((map, replay, player_names)) => {
                let prev_broadcast_hud = old_game.broadcast_hud.take();
                drop(old_game);
                let mut next = GameView::new_with_tags(
                    &self.args,
                    &self.view,
                    map,
                    replay,
                    self.tfl_tags.clone(),
                );
                next.film.end_tick = None;
                next.spectator = Some(crate::spectator::tfl::TflSpectatorState::new(
                    spectator.session,
                    player_names,
                    game_dir,
                ));
                let broadcast =
                    crate::replay_hud::BroadcastSessionData::from_previous(prev_broadcast_hud);
                let auto_cam = broadcast.state.auto_camera_enabled;
                if let Some(hud) = next.hud.as_mut() {
                    hud.set_scores_toggled(broadcast.state.scores_toggled);
                }
                next.broadcast_hud = Some(broadcast);
                if auto_cam {
                    next.engage_auto_camera();
                }
                next.reseed_tfl_alive_monsters();
                next.sync_broadcast_hud_for_render();
                self.game = Some(next);
                self.last_tick = Instant::now();
                true
            }
            Err(e) => {
                tracing::error!(
                    "spectator: failed to load next TFL match {}: {e:#}",
                    match_start.match_id
                );
                spectator.session.fail_transition(format!(
                    "Failed to load match {}: {e}",
                    match_start.match_id
                ));
                old_game.spectator = Some(spectator);
                self.game = Some(old_game);
                false
            }
        }
    }
}
