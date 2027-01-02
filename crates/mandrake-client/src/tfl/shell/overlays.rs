use super::*;

#[cfg(not(target_arch = "wasm32"))]
pub(in crate::tfl) fn sprite_cache_overlay_needed(
    archive: &mandrake_tag::TagArchive,
    cache_dir: &std::path::Path,
    installed: bool,
    sprite_interpolation: bool,
) -> bool {
    installed
        && sprite_interpolation
        && crate::sprite_interp_gen::TflSpriteCacheGen::missing_count(archive, cache_dir) > 0
}

#[cfg(not(target_arch = "wasm32"))]
pub(in crate::tfl) enum SpriteCachePhase {
    Prompt {
        archive: std::sync::Arc<mandrake_tag::TagArchive>,
        cache_dir: std::path::PathBuf,
        prompt: Option<mandrake_dialogs::tfl::TflSpriteCachePrompt>,
    },
    Generating {
        generator: Box<crate::sprite_interp_gen::TflSpriteCacheGen>,
        screen: Option<mandrake_dialogs::tfl::TflProgressScreen>,
        next_step_at: Instant,
    },
}

#[cfg(not(target_arch = "wasm32"))]
pub(in crate::tfl) struct SpriteCacheOverlay {
    pub(in crate::tfl) phase: SpriteCachePhase,
    pub(in crate::tfl) gpu: Option<MenuGpu>,
    pub(in crate::tfl) pending_game: Option<(TflMap, Option<TflReplay>)>,
    pub(in crate::tfl) events: Vec<UiEvent>,
    pub(in crate::tfl) modifiers: ModifiersState,
    pub(in crate::tfl) is_integrated_or_cpu: bool,
}

pub(in crate::tfl) struct QuitDialogCache {
    dialog: Option<TflQuitDialog>,
    tags: Option<std::sync::Arc<mandrake_tag::TagArchive>>,
}

impl QuitDialogCache {
    pub(in crate::tfl) fn new(tags: Option<std::sync::Arc<mandrake_tag::TagArchive>>) -> Self {
        Self { dialog: None, tags }
    }

    pub(in crate::tfl) fn sync_tags(&mut self, tags: std::sync::Arc<mandrake_tag::TagArchive>) {
        if self
            .tags
            .as_ref()
            .is_some_and(|existing| std::sync::Arc::ptr_eq(existing, &tags))
        {
            return;
        }
        self.dialog = None;
        self.tags = Some(tags);
    }
}

impl TflApp {
    pub(in crate::tfl) fn open_quit_dialog(
        cache: &mut QuitDialogCache,
        dir: Option<std::path::PathBuf>,
    ) -> Option<TflQuitDialog> {
        if let Some(quit) = cache.dialog.take() {
            return Some(quit);
        }
        if let Some(tags) = cache.tags.as_ref() {
            return TflQuitDialog::open_shared(std::sync::Arc::clone(tags));
        }
        let tags = dir
            .and_then(|d| mandrake_tag::tag_files::open_tfl_tags(&d).ok())
            .map(std::sync::Arc::new)?;
        let quit = TflQuitDialog::open_shared(std::sync::Arc::clone(&tags));
        cache.tags = Some(tags);
        quit
    }

    pub(in crate::tfl) fn close_quit_dialog(
        cache: &mut QuitDialogCache,
        quit: &mut Option<TflQuitDialog>,
    ) {
        if let Some(mut dialog) = quit.take() {
            dialog.frame_screen(&mandrake_session::Screen::Playing { overlay: None }, &[], 0);
            cache.dialog = Some(dialog);
        }
    }

    pub(in crate::tfl) fn quit_frame(&mut self) {
        let now = self.started.elapsed().as_millis() as u64;
        let Some(menus) = self.menus.as_mut() else {
            self.net_quit_frame(now);
            return;
        };
        let Some(game) = self.game.as_mut() else {
            return;
        };
        if let Some(net) = game.live.as_mut().and_then(|l| l.game.net_mut()) {
            for event in net.play.take_session_events() {
                menus
                    .session
                    .game_event(mandrake_session::GameEvent::Net(event));
            }
            let may_open = game.overlays.quit.is_none()
                && matches!(
                    menus.session.screen(),
                    mandrake_session::Screen::Playing { overlay: None }
                );
            for event in net.trading_events(game.replay.as_ref(), may_open) {
                menus
                    .session
                    .game_event(mandrake_session::GameEvent::Net(event));
            }
        }
        let trading = matches!(
            menus.session.screen(),
            mandrake_session::Screen::Playing {
                overlay: Some(mandrake_session::Overlay::UnitTrading(_))
            }
        );
        if trading && game.overlays.quit.is_none() {
            let dir = menus.session.tfl().map(|t| t.game_dir.clone());
            game.overlays.quit = Self::open_quit_dialog(&mut self.quit_cache, dir);
            println!("TFL network game: untr open");
        }
        let quit_actions = if let Some(quit) = game.overlays.quit.as_mut() {
            let events = std::mem::take(&mut game.overlays.quit_events);
            quit.frame(&menus.session, &events, now)
        } else {
            Vec::new()
        };
        if !quit_actions.is_empty() {
            let sim = game.replay.as_ref().and_then(TflReplay::sim);
            let net = game.live.as_ref().and_then(|l| l.game.net());
            apply_tfl_quit_actions(
                menus,
                quit_actions,
                |menus| {
                    if let (Some(sim), Some(net)) = (sim, net) {
                        menus.report_metaserver_game_score(sim, net);
                    }
                },
                |menus, action| menus.session.act(action),
            );
        }
        let launch = match game.live.as_ref().and_then(|l| l.game.solo()) {
            Some(live) => {
                let _ = menus.metaserver_step(None);
                tfl_menu::take_game_requests(
                    &mut menus.session,
                    menus.progress.as_ref(),
                    live,
                    tfl_live::save::saves_dir,
                    &mut game.save.snapshots,
                )
            }
            None => {
                let mut net = game.live.as_mut().and_then(|l| l.game.net_mut());
                let from_meta = menus.metaserver_step(net.as_deref_mut());
                let from_pump = menus.pump(net);
                menus.drain_metaserver_requests();
                from_meta.or(from_pump)
            }
        };
        let is_net = game.live.as_ref().is_some_and(|l| l.game.is_net());
        if is_net
            && launch.is_none()
            && matches!(menus.session.screen(), mandrake_session::Screen::Net(_))
        {
            self.net_game_to_menus(None);
            return;
        }
        let screen = menus.session.screen();
        let playing = matches!(screen, mandrake_session::Screen::Playing { .. });
        let loading = matches!(
            screen,
            mandrake_session::Screen::Loading(_) | mandrake_session::Screen::Restoring(_)
        );
        let open = matches!(
            screen,
            mandrake_session::Screen::Playing { overlay: Some(_) }
        );
        if launch.is_none() && (playing || loading) {
            if !open && game.overlays.quit.is_some() {
                println!("TFL game: resumed");
                Self::close_quit_dialog(&mut self.quit_cache, &mut game.overlays.quit);
                if let Some(live) = game.live.as_mut() {
                    live.mouse = Mouse {
                        cursor: live.mouse.cursor,
                        ..Mouse::default()
                    };
                }
            }
            return;
        }
        if self.load.drop_game(launch.is_some()) {
            println!("TFL game: Quit");
            self.leave_game();
        } else if let Some(launch) = launch {
            println!("TFL game: ended for {launch:?}");
            menus.dialogs.reset();
            Self::close_quit_dialog(&mut self.quit_cache, &mut game.overlays.quit);
            self.end_live_game();
            self.load = LoadFlow::begin(launch, self.load_clock());
        }
    }

    pub(in crate::tfl) fn net_quit_frame(&mut self, now: u64) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        if Self::net_trade_frame(game, &self.args, &mut self.quit_cache, now) {
            return;
        }
        let (Some(quit), Some(paused)) = (
            game.overlays.quit.as_mut(),
            game.overlays.net_pause.as_ref(),
        ) else {
            return;
        };
        let events = std::mem::take(&mut game.overlays.quit_events);
        let screen = mandrake_session::Screen::Playing {
            overlay: Some(mandrake_session::Overlay::Paused(paused)),
        };
        let actions = quit.frame_screen(&screen, &events, now);
        for action in actions {
            match action {
                mandrake_session::Action::Resume => {
                    println!("TFL network game: the quit dialog closed");
                    Self::close_quit_dialog(&mut self.quit_cache, &mut game.overlays.quit);
                    game.overlays.net_pause = None;
                    if let Some(live) = game.live.as_mut() {
                        live.mouse = Mouse {
                            cursor: live.mouse.cursor,
                            ..Mouse::default()
                        };
                    }
                    return;
                }
                mandrake_session::Action::QuitToMenu => {
                    println!("TFL network game: Quit");
                    self.leave_game();
                    return;
                }
                other => tracing::debug!(?other, "TFL network game: not in its quit dialog"),
            }
        }
    }

    pub(in crate::tfl) fn net_trade_frame(
        game: &mut GameView,
        args: &Args,
        quit_cache: &mut QuitDialogCache,
        now: u64,
    ) -> bool {
        use mandrake_session::net::NetEvent;
        let Some(net) = game.live.as_mut().and_then(|l| l.game.net_mut()) else {
            return false;
        };
        for event in net.trading_events(game.replay.as_ref(), game.overlays.quit.is_none()) {
            match event {
                NetEvent::UnitTrading(trade) => {
                    let dir = crate::tfl_game::chosen_game(args).1;
                    game.overlays.quit = Self::open_quit_dialog(quit_cache, dir);
                    if game.overlays.quit.is_some() {
                        game.overlays.net_trade = Some(*trade);
                        println!("TFL network game: untr open");
                    }
                }
                NetEvent::TradingOver => {
                    if let Some(trade) = game.overlays.net_trade.take() {
                        net.trade_units(&trade.counts);
                        Self::close_quit_dialog(quit_cache, &mut game.overlays.quit);
                        println!("TFL network game: untr closed at the planning time's end");
                    }
                }
                _ => {}
            }
        }
        let (Some(quit), Some(trade)) = (
            game.overlays.quit.as_mut(),
            game.overlays.net_trade.as_mut(),
        ) else {
            return false;
        };
        let events = std::mem::take(&mut game.overlays.quit_events);
        let actions = quit.frame_screen(
            &mandrake_session::Screen::Playing {
                overlay: Some(mandrake_session::Overlay::UnitTrading(trade)),
            },
            &events,
            now,
        );
        for action in actions {
            match action {
                mandrake_session::Action::SetTradeCounts(counts)
                    if counts.len() == trade.counts.len() =>
                {
                    trade.counts = counts;
                }
                mandrake_session::Action::Ok | mandrake_session::Action::Cancel => {
                    if action == mandrake_session::Action::Ok {
                        net.trade_units(&trade.counts);
                    }
                    println!("TFL network game: untr closed ({action:?})");
                    Self::close_quit_dialog(quit_cache, &mut game.overlays.quit);
                    game.overlays.net_trade = None;
                    return false;
                }
                other => tracing::debug!(?other, "TFL network game: not in untr"),
            }
        }
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::tfl) fn disable_tfl_sprite_interpolation(&mut self) {
        self.view.sprite_interpolation = false;
        crate::sprite_interp::install(false);
        if let Some(path) = crate::settings::user_settings_path()
            && let Err(e) = crate::settings::save_tfl_sprite_interpolation(&path, false)
        {
            tracing::warn!(
                "TFL: failed saving sprite_interpolation = false to {}: {e}",
                path.display()
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::tfl) fn finish_sprite_cache_overlay(&mut self) {
        let pending = self.sprite_gen.take().and_then(|o| o.pending_game);
        if let Some((map, replay)) = pending {
            self.game = Some(GameView::new_with_tags(
                &self.args,
                &self.view,
                map,
                replay,
                self.tfl_tags.clone(),
            ));
            self.sync_tfl_map_console_cvars();
        }
        self.last_tick = Instant::now();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::tfl) fn draw_overlay_cursor(&mut self, frame: &mut SceneFrame<'_>) {
        if let (Some(cursor), Some(at)) = (self.cursor.as_mut(), self.mouse) {
            let ui_filter = frame.ui.filter(self.ui_filter).into();
            cursor.draw(
                frame.device,
                frame.queue,
                frame.formats.interface,
                frame.encoder,
                frame.interface,
                &frame.ui,
                at,
                ui_filter,
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::tfl) fn sprite_cache_event(&mut self, event: &WindowEvent) {
        let Some(overlay) = self.sprite_gen.as_mut() else {
            return;
        };
        let fit = CanvasFit::new(self.size, CANVAS);
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = fit.to_canvas(position.x.floor() as i32, position.y.floor() as i32);
                overlay.events.push(UiEvent::PointerMoved { x, y });
            }
            WindowEvent::ModifiersChanged(m) => overlay.modifiers = m.state(),
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                crate::menu_input::key_events(
                    event.physical_key,
                    pressed,
                    event.repeat,
                    event.text.as_deref(),
                    overlay.modifiers,
                    &mut overlay.events,
                );
            }
            WindowEvent::Focused(false) => {
                overlay.modifiers = ModifiersState::empty();
            }
            other => overlay.events.extend(crate::menu_input::ui_event(other)),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::tfl) fn step_sprite_cache_gen(&mut self, frame: &mut SceneFrame<'_>) -> bool {
        let now_ms = self.started.elapsed().as_millis() as u64;
        let menu_filter = self.menu_filter;
        let Some(overlay) = self.sprite_gen.as_mut() else {
            return false;
        };
        let events = std::mem::take(&mut overlay.events);

        enum Action {
            Continue,
            StartBuild,
            SkipOrCancel,
            Finish,
        }

        let action = match &mut overlay.phase {
            SpriteCachePhase::Prompt {
                archive, prompt, ..
            } => {
                if prompt.is_none() {
                    *prompt = mandrake_dialogs::tfl::TflSpriteCachePrompt::new(
                        std::sync::Arc::clone(archive),
                        overlay.is_integrated_or_cpu,
                    );
                }
                let Some(prompt_dialog) = prompt.as_mut() else {
                    self.finish_sprite_cache_overlay();
                    return false;
                };
                match prompt_dialog.handle_events(&events, now_ms) {
                    Some(mandrake_dialogs::tfl::SpriteCachePromptChoice::BuildCache) => {
                        Action::StartBuild
                    }
                    Some(mandrake_dialogs::tfl::SpriteCachePromptChoice::Skip) => {
                        Action::SkipOrCancel
                    }
                    None => {
                        let menu_gpu = overlay.gpu.get_or_insert_with(|| {
                            MenuGpu::new(&InterfaceFrame {
                                device: frame.device,
                                queue: frame.queue,
                                encoder: frame.encoder,
                                target: frame.interface,
                                format: frame.formats.interface,
                                size: frame.size,
                            })
                        });
                        menu_gpu.draw(
                            &mut InterfaceFrame {
                                device: frame.device,
                                queue: frame.queue,
                                encoder: frame.encoder,
                                target: frame.interface,
                                format: frame.formats.interface,
                                size: frame.size,
                            },
                            prompt_dialog.menu_canvas(),
                            menu_filter,
                        );
                        Action::Continue
                    }
                }
            }
            SpriteCachePhase::Generating {
                generator,
                screen,
                next_step_at,
            } => {
                if let Some(screen) = screen.as_mut()
                    && screen.handle_events(&events, now_ms)
                {
                    Action::SkipOrCancel
                } else {
                    let now = Instant::now();
                    let step = if now >= *next_step_at {
                        let step_start = Instant::now();
                        let res = generator.step(
                            frame.device,
                            frame.queue,
                            std::time::Duration::from_millis(25),
                        );
                        if matches!(res, crate::sprite_interp_gen::StepResult::Working) {
                            let cooldown = crate::sprite_interp_gen::adaptive_step_cooldown(
                                step_start.elapsed(),
                                overlay.is_integrated_or_cpu,
                            );
                            *next_step_at = Instant::now() + cooldown;
                        }
                        Some(res)
                    } else {
                        None
                    };
                    match step {
                        None | Some(crate::sprite_interp_gen::StepResult::Working) => {
                            let (status, frac) = generator.status();
                            if let Some(screen) = screen.as_mut() {
                                screen.update(&status, frac);
                                let menu_gpu = overlay.gpu.get_or_insert_with(|| {
                                    MenuGpu::new(&InterfaceFrame {
                                        device: frame.device,
                                        queue: frame.queue,
                                        encoder: frame.encoder,
                                        target: frame.interface,
                                        format: frame.formats.interface,
                                        size: frame.size,
                                    })
                                });
                                menu_gpu.draw(
                                    &mut InterfaceFrame {
                                        device: frame.device,
                                        queue: frame.queue,
                                        encoder: frame.encoder,
                                        target: frame.interface,
                                        format: frame.formats.interface,
                                        size: frame.size,
                                    },
                                    screen.menu_canvas(),
                                    menu_filter,
                                );
                            }
                            Action::Continue
                        }
                        Some(crate::sprite_interp_gen::StepResult::Done { generated, elapsed }) => {
                            println!(
                                "TFL: generated {generated} sprite interpolation cache files in {:.2}s",
                                elapsed.as_secs_f64()
                            );
                            Action::Finish
                        }
                        Some(crate::sprite_interp_gen::StepResult::Failed(err)) => {
                            tracing::warn!(
                                "TFL: sprite interpolation cache generation failed ({err}); continuing with drawn frames"
                            );
                            Action::Finish
                        }
                    }
                }
            }
        };

        match action {
            Action::Continue => {
                self.draw_overlay_cursor(frame);
                true
            }
            Action::StartBuild => {
                let Some(overlay) = self.sprite_gen.as_mut() else {
                    return false;
                };
                let (archive, cache_dir) = match &overlay.phase {
                    SpriteCachePhase::Prompt {
                        archive, cache_dir, ..
                    } => (std::sync::Arc::clone(archive), cache_dir.clone()),
                    SpriteCachePhase::Generating { .. } => return true,
                };
                let Some(generator) = crate::sprite_interp_gen::TflSpriteCacheGen::start(
                    std::sync::Arc::clone(&archive),
                    cache_dir,
                ) else {
                    self.finish_sprite_cache_overlay();
                    return false;
                };
                let mut screen = mandrake_dialogs::tfl::TflProgressScreen::new(archive);
                let (status, frac) = generator.status();
                if let Some(screen) = screen.as_mut() {
                    screen.update(&status, frac);
                    let menu_gpu = overlay.gpu.get_or_insert_with(|| {
                        MenuGpu::new(&InterfaceFrame {
                            device: frame.device,
                            queue: frame.queue,
                            encoder: frame.encoder,
                            target: frame.interface,
                            format: frame.formats.interface,
                            size: frame.size,
                        })
                    });
                    menu_gpu.draw(
                        &mut InterfaceFrame {
                            device: frame.device,
                            queue: frame.queue,
                            encoder: frame.encoder,
                            target: frame.interface,
                            format: frame.formats.interface,
                            size: frame.size,
                        },
                        screen.menu_canvas(),
                        menu_filter,
                    );
                }
                overlay.phase = SpriteCachePhase::Generating {
                    generator: Box::new(generator),
                    screen,
                    next_step_at: Instant::now(),
                };
                self.draw_overlay_cursor(frame);
                true
            }
            Action::SkipOrCancel => {
                self.disable_tfl_sprite_interpolation();
                self.finish_sprite_cache_overlay();
                false
            }
            Action::Finish => {
                self.finish_sprite_cache_overlay();
                false
            }
        }
    }
}

pub(in crate::tfl) fn draw_menus(
    gpu: &Gpu<'_>,
    menus: &mut Menus,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    size: (u32, u32),
    cutscene_filter: InterfaceFilter,
) {
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("TFL Menus Clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    }));
    if let Some(playing) = menus.movie.as_mut() {
        if let Some(film) = playing.film.as_mut() {
            film.draw(
                gpu.device,
                gpu.queue,
                encoder,
                target,
                gpu.interface_format,
                size,
                cutscene_filter,
            );
        }
        return;
    }
    let menu_gpu = menus.gpu.get_or_insert_with(|| {
        MenuGpu::new(&InterfaceFrame {
            device: gpu.device,
            queue: gpu.queue,
            encoder,
            target,
            format: gpu.interface_format,
            size,
        })
    });
    menu_gpu.draw(
        &mut InterfaceFrame {
            device: gpu.device,
            queue: gpu.queue,
            encoder,
            target,
            format: gpu.interface_format,
            size,
        },
        menus.dialogs.menu_canvas(),
        gpu.menu_filter,
    );
}

pub(in crate::tfl) fn draw_quit(
    gpu: &Gpu<'_>,
    game: &mut GameView,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    size: (u32, u32),
) {
    let Some(quit) = game.overlays.quit.as_ref() else {
        return;
    };
    let quit_gpu = game
        .overlays
        .quit_gpu
        .get_or_insert_with(|| LiveGpu::new(gpu.device, gpu.interface_format));
    quit_gpu.draw_quit(
        (gpu.device, gpu.queue),
        quit,
        encoder,
        (target, size),
        (gpu.menu_filter, gpu.ui),
    );
}
