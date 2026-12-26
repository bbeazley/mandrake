use super::*;

impl Menu {
    pub(in crate::app) fn handle_console_wheel(
        &mut self,
        delta: winit::event::MouseScrollDelta,
    ) -> bool {
        if !self.menu_console.is_open() {
            return false;
        }
        let notches = self.wheel_notches.push(delta);
        if notches != 0 {
            self.menu_console.handle_mouse_wheel(notches);
        }
        true
    }

    pub(in crate::app) fn has_active_text_input(&self) -> bool {
        self.front_end.has_active_text_input()
    }

    pub(in crate::app) fn cancel_pointer_tracking(&mut self) {
        self.events.push(UiEvent::PointerMoved { x: -1, y: -1 });
        self.events.push(UiEvent::Button {
            left: true,
            pressed: false,
        });
        self.front_end_dirty = true;
    }

    pub(in crate::app) fn sync_menu_console_initial(&mut self, host: &ShellHost) {
        use crate::dev_console::CvarValue;
        use crate::dev_console::host_common::{
            CommonCvarTargets, sampling_to_cvar, sprite_filter_to_cvar, water_mode_to_cvar,
        };

        let initial_fps_cap = crate::startup::fps_cap_wanted(&host.args).0;
        let zoom = match host.ui_mode {
            crate::ui_scale::UiScaleMode::Zoom(z) => z,
            _ => 100,
        };
        let night = host
            .args
            .night_brightness
            .unwrap_or(crate::lighting::NIGHT_BRIGHTNESS_DEFAULT);
        let link = host.audio.as_ref().map(crate::audio_out::AudioOutput::link);
        let r = &mut self.menu_console.registry;
        CommonCvarTargets {
            ui_zoom_pct: zoom,
            initial_fps_cap,
            frame_budget_enabled: host.args.frame_budget.is_some(),
            ao_config: host.view.ao_config,
            resolution_scale: host.view.resolution_scale,
            audio_link: link.as_ref(),
            sound_3d: host.args.sound_3d_enabled(),
            hrtf_fallback: host.args.hrtf_enabled(),
            reverb: host.args.reverb_mode(),
            control_options: &host.controls.options,
            async_streaming: host.view.async_streaming,
            stream_budget_mb: host.view.stream_budget_mb,
        }
        .sync_initial(r);
        r.sync_initial("display.night_brightness", CvarValue::Int(i32::from(night)));
        r.sync_initial(
            "render.sampling",
            CvarValue::enum_val(
                sampling_to_cvar(host.view.sampling),
                crate::dev_console::cvar::SAMPLING_CHOICES,
            ),
        );
        r.sync_initial(
            "render.sprites",
            CvarValue::enum_val(
                sprite_filter_to_cvar(host.view.sprite_filter),
                crate::dev_console::cvar::SPRITE_FILTER_CHOICES,
            ),
        );
        r.sync_initial(
            "render.lighting",
            CvarValue::Bool(host.args.lighting != Some(crate::args::Lighting::Off)),
        );
        r.sync_initial(
            "render.fog",
            CvarValue::Bool(host.args.fog != Some(crate::args::Fog::Off)),
        );
        r.sync_initial(
            "render.water",
            CvarValue::enum_val(
                water_mode_to_cvar(host.view.water, &host.view.water_maps),
                crate::dev_console::cvar::WATER_CHOICES,
            ),
        );
        if let Some(shore_waves) = host.view.water_shore_waves {
            r.sync_initial("water.shore_waves", CvarValue::Float(shore_waves));
        }
        r.sync_initial(
            "render.fire",
            CvarValue::enum_val(
                if host.view.fire.is_enhanced() {
                    "enhanced"
                } else {
                    "off"
                },
                crate::dev_console::cvar::FIRE_CHOICES,
            ),
        );
    }

    pub(in crate::app) fn window_event(&mut self, event: &WindowEvent, held: ModifiersState) {
        if let Some(film) = &mut self.cutscene {
            if cutscene::is_skip(event) {
                film.skip();
            }
            return;
        }
        if let WindowEvent::KeyboardInput { event: key, .. } = event {
            key_events(
                key.physical_key,
                key.state == ElementState::Pressed,
                key.repeat,
                key.text.as_deref(),
                held,
                &mut self.events,
            );
        } else {
            push_ui_event(event, &mut self.wheel_notches, &mut self.events);
        }
    }

    pub(super) fn run_front_end(
        &mut self,
        size: (u32, u32),
        now_ms: u64,
        shift_held: bool,
        ctrl_held: bool,
        on_before_quit_to_menu: &mut impl FnMut(&mut Self),
    ) {
        self.event_buf.clear();
        std::mem::swap(&mut self.events, &mut self.event_buf);
        let input = FrameInput {
            now_ms,
            size,
            events: &self.event_buf,
            sound_busy: self.sound.busy(),
            shift_held,
            ctrl_held,
        };
        let on_briefing = matches!(self.session.screen(), Screen::Briefing(_));
        if !on_briefing {
            self.briefing_drawn = false;
        }
        self.front_end_on_briefing = on_briefing;
        match self.session.screen() {
            Screen::Briefing(briefing) => self.sound.set_plugins(&briefing.art_plugins),
            Screen::Postgame(postgame) => self.sound.set_plugins(&postgame.art_plugins),
            _ => {}
        }
        self.front_end
            .set_metaserver_settings(self.session.metaserver_settings().cloned());
        let out = self.front_end.frame_with_metaserver_and_fetch(
            &self.session.screen(),
            self.session.metaserver_screen().as_ref(),
            self.session.plugin_fetch_modal(),
            &input,
        );
        self.event_buf.clear();
        for action in out.actions {
            log_menu_action(&action);
            if action == Action::QuitToMenu {
                on_before_quit_to_menu(self);
            }
            self.session.act(action);
        }
        for action in out.metaserver_actions {
            log_metaserver_action(&action);
            crate::metaserver::note_metaserver_action_for_cli_override(
                &action,
                &mut self.cli_metaserver_host,
            );
            self.session.metaserver_action(action);
        }
        self.pending_clicked_urls.extend(out.clicked_urls);
        for cue in out.sounds {
            self.sound.cue(cue, now_ms);
        }
    }

    #[cfg(test)]
    pub(in crate::app) fn step(
        &mut self,
        size: (u32, u32),
        shift_held: bool,
        ctrl_held: bool,
        tick: Option<u32>,
    ) -> Vec<Request> {
        self.step_with_quit_hook(size, shift_held, ctrl_held, tick, |_| {})
    }

    pub(in crate::app) fn step_with_quit_hook(
        &mut self,
        size: (u32, u32),
        shift_held: bool,
        ctrl_held: bool,
        tick: Option<u32>,
        mut on_before_quit_to_menu: impl FnMut(&mut Self),
    ) -> Vec<Request> {
        self.shift_held = shift_held;
        self.ctrl_held = ctrl_held;
        self.front_end_dirty = false;
        let mut film_requests = self.step_cutscene();
        let now_ms = self.clock.elapsed().as_millis() as u64;
        self.sound.update(now_ms);
        if !matches!(self.session.screen(), Screen::Postgame(_)) {
            self.sound.end_ambient();
        }
        self.run_front_end(
            size,
            now_ms,
            shift_held,
            ctrl_held,
            &mut on_before_quit_to_menu,
        );
        self.run_script(tick, &mut on_before_quit_to_menu);
        if let Some(action) = answer_to_unbuilt_screen(&self.session.screen()) {
            info!("menu: {action:?}: this screen has no dialog yet");
            self.session.act(action);
            self.front_end_dirty = true;
        }
        self.after_session();
        if !matches!(self.session.screen(), Screen::Briefing(_)) {
            self.briefing_drawn = false;
        }
        film_requests.extend(self.session.take_requests());
        film_requests
    }

    pub(super) fn run_script(
        &mut self,
        tick: Option<u32>,
        on_before_quit_to_menu: &mut impl FnMut(&mut Self),
    ) {
        let Some(&step) = self.script.front() else {
            return;
        };
        if step == ScriptStep::FailNextLoad {
            self.script.pop_front();
            self.fail_next_load = true;
            return;
        }
        let at = |from: u32| tick.is_some_and(|tick| tick >= from);
        let actions: &[Action] = match (self.session.screen(), step) {
            (Screen::MainMenu(_), ScriptStep::Tutorial) => &[Action::Tutorial],
            (Screen::MainMenu(_), ScriptStep::Quit) => &[Action::Quit],
            (Screen::MainMenu(_), ScriptStep::Intro) => &[Action::ReplayIntro],
            (Screen::Postgame(_), ScriptStep::Restart) => &[Action::RestartLevel],
            (Screen::Postgame(_), ScriptStep::Next) => &[Action::NextLevel],
            (Screen::Postgame(_), ScriptStep::Skip) => &[Action::SkipLevel],
            (Screen::Postgame(_), ScriptStep::Menu) => &[Action::QuitToMenu],
            (Screen::FilmReport(_), ScriptStep::Menu) => &[Action::CloseReport],
            (Screen::Playing { overlay: None }, ScriptStep::Pause(t)) if at(t) => {
                &[Action::OpenPause]
            }
            (Screen::Playing { overlay: None }, ScriptStep::PauseRestart(t)) if at(t) => {
                &[Action::OpenPause, Action::RestartLevel]
            }
            (Screen::Playing { overlay: None }, ScriptStep::PauseQuit(t)) if at(t) => {
                &[Action::OpenPause, Action::QuitToMenu]
            }
            (Screen::Playing { overlay: None }, ScriptStep::PauseResume(t)) if at(t) => {
                &[Action::OpenPause, Action::Resume]
            }
            _ => return,
        };
        info!("--session-script: {step:?}");
        self.script.pop_front();
        for action in actions {
            if *action == Action::QuitToMenu {
                on_before_quit_to_menu(self);
            }
            self.session.act(action.clone());
        }
        self.front_end_dirty = true;
    }

    pub(in crate::app) fn draw(&mut self, gpu: &ShellGpu, fade: f32) {
        let Some(frame) = acquire_surface(
            &gpu.surface,
            &gpu.device,
            &gpu.surface_config,
            &mut self.timeouts,
        ) else {
            return;
        };
        let format = crate::window_surface::SurfaceFormats::of(&gpu.surface_config).interface;
        let target = window_surface::frame_texture(gpu.canvas.as_ref(), &frame);
        let view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(format),
            ..Default::default()
        });
        let size = (gpu.surface_config.width, gpu.surface_config.height);
        let submitted = self.encode(&gpu.device, &gpu.queue, &view, format, size, fade);
        let present = gpu.canvas.as_ref().map(|canvas| {
            let mut encoder = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Front End Canvas Encoder"),
                });
            window_surface::present_canvas(Some(canvas), &mut encoder, &frame);
            encoder.finish()
        });
        gpu.queue.submit(std::iter::once(submitted).chain(present));
        gpu.queue.present(frame);
    }

    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        fade: f32,
    ) -> wgpu::CommandBuffer {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Menu Frame"),
        });
        clear_target(&mut encoder, target, wgpu::Color::BLACK, "Menu Clear");
        match &mut self.cutscene {
            Some(film) => film.draw(
                device,
                queue,
                &mut encoder,
                target,
                format,
                size,
                self.config.cutscene_filter.into(),
            ),
            None => DrawInterface::draw(
                self,
                &mut InterfaceFrame {
                    device,
                    queue,
                    encoder: &mut encoder,
                    target,
                    format,
                    size,
                },
            ),
        }
        if fade > 0.0 {
            self.fade
                .get_or_insert_with(|| mandrake_render::ScreenFade::new(device, format))
                .encode(&mut encoder, target, fade);
        }
        if !self.over_the_game() && self.menu_console.is_open() {
            let Self {
                front_end,
                console_overlay,
                console_renderer,
                menu_console,
                clock,
                ..
            } = self;
            let font = front_end.font();
            let locale = front_end.locale();
            let overlay = console_overlay.get_or_insert_with(|| {
                mandrake_render::overlay::OverlayRenderer::new(device, format)
            });
            overlay.begin_frame();
            console_renderer.update(
                overlay,
                device,
                queue,
                size.0 as i32,
                size.1 as i32,
                0,
                menu_console,
                crate::dev_console::ConsoleStatus::new("Myth II", "menu"),
                font,
                locale,
            );
            let elapsed_ms = clock.elapsed().as_millis() as u64;
            let draws = console_renderer.draws(
                menu_console,
                crate::dev_console::DevConsole::cursor_blink_visible(elapsed_ms),
            );
            overlay.encode(device, queue, &mut encoder, target, size, &draws);
        }
        encoder.finish()
    }

    pub(super) fn sync_front_end(&mut self, size: (u32, u32)) {
        if !self.front_end_dirty {
            return;
        }
        self.front_end_dirty = false;
        let now_ms = self.clock.elapsed().as_millis() as u64;
        self.run_front_end(size, now_ms, self.shift_held, self.ctrl_held, &mut |_| {});
    }
    pub(super) fn mark_frame_drawn(&mut self) {
        if self.front_end_on_briefing && self.cutscene.is_none() {
            self.briefing_drawn = true;
        }
    }
}
