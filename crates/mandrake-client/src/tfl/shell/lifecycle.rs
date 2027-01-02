use super::*;

impl TflApp {
    pub(in crate::tfl) fn load_clock(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub(in crate::tfl) fn step_load(&mut self) {
        let now = self.load_clock();
        if matches!(self.load, LoadFlow::Idle) && self.game.is_none() {
            let launch = self.menus.as_mut().and_then(Menus::frame);
            match launch {
                Some(TflLaunch::Quit) => self.launch(TflLaunch::Quit),
                Some(launch)
                    if self
                        .menus
                        .as_mut()
                        .is_some_and(|m| std::mem::take(&mut m.on_black)) =>
                {
                    self.load = LoadFlow::Start(launch);
                }
                Some(launch) => {
                    if let Some(menus) = self.menus.as_mut() {
                        menus.fade_sound();
                    }
                    self.load = LoadFlow::begin(launch, now);
                }
                None => {}
            }
        } else if let Some(menus) = self.menus.as_mut() {
            menus.events.clear();
            let now_ms = menus.now_ms();
            menus.sound.update(now_ms);
            if self.game.is_none() {
                let _ = menus.metaserver_step(None);
            }
        }
        match self.load.step(now) {
            LoadWork::Start(launch) => {
                self.game = None;
                self.launch(launch);
            }
            LoadWork::Loaded => {
                self.last_tick = Instant::now();
                let net = self
                    .game
                    .as_ref()
                    .and_then(|g| g.live.as_ref())
                    .is_some_and(|l| l.game.is_net());
                if let Some(menus) = self.menus.as_mut()
                    && self.game.is_some()
                    && !net
                {
                    menus
                        .session
                        .game_event(mandrake_session::GameEvent::Loaded);
                }
            }
            LoadWork::AttachGpu => {
                if self
                    .game
                    .as_ref()
                    .is_some_and(|g| g.save.restoring.is_some())
                {
                    self.load.restore();
                    self.restore_step();
                }
            }
            LoadWork::Restore => self.restore_step(),
            LoadWork::None | LoadWork::ForMap | LoadWork::PollLoad { .. } => {}
        }
    }

    pub(in crate::tfl) fn restore_step(&mut self) {
        let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::TflLoad);
        let (Some(game), Some(menus)) = (self.game.as_mut(), self.menus.as_mut()) else {
            self.load.restored();
            return;
        };
        let Some(end) = game.save.restoring else {
            self.load.restored();
            return;
        };
        let replay = &mut game.replay;
        let step = game
            .live
            .as_mut()
            .and_then(|l| l.game.solo_mut())
            .map(|live| {
                live.restore_step(replay, end, RESTORE_FRAME_BUDGET)
                    .map(|over| (over, live.tick()))
            });
        match step {
            Some(Ok((over, tick))) => {
                menus
                    .session
                    .game_event(mandrake_session::GameEvent::Restoring { ticks: tick });
                if over {
                    println!("TFL game: restored to tick {tick}");
                    game.save.restoring = None;
                    game.interp.motion_tick = None;
                    if let Some(mut old) = game.live.take() {
                        old.sound.stop();
                        let at = (old.level, old.difficulty);
                        let live = Live::start(game, old.game, &self.args, self.audio.clone(), at);
                        game.live = Some(live);
                    }
                    self.load.restored();
                }
                let now_ms = menus.now_ms();
                let input = MenuInput {
                    events: &[],
                    now_ms,
                    shift: false,
                    ctrl: false,
                    g_held: false,
                    music_busy: false,
                };
                let _ = menus.dialogs.frame(&menus.session, &input);
            }
            Some(Err(e)) => self.restore_failed(e),
            None => self.restore_failed("not a solo game".to_owned()),
        }
    }

    pub(in crate::tfl) fn snapshot_read(&mut self, gpu: &Gpu<'_>, _size: (u32, u32)) {
        let (Some(game), Some(menus)) = (self.game.as_mut(), self.menus.as_mut()) else {
            return;
        };
        let Some(copy) = game.save.snapshot_copy.take() else {
            return;
        };
        let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::TflSnapshotRead);
        let snapshot = copy
            .and_then(|c| c.read(gpu.device).ok())
            .map(|(size, pixels)| {
                crate::app::save_game::snapshot_of_frame(
                    size,
                    &pixels.to_rgba8(),
                    (0, 0, size.0, size.1),
                )
            });
        if snapshot.is_none() {
            tracing::warn!("TFL game: the frame couldn't be read for the snapshot");
        }
        let lines = tfl_menu::snapshot_drawn(
            &mut menus.session,
            &mut game.save.snapshots,
            snapshot,
            tfl_live::save::saves_dir().as_deref(),
        );
        if let Some(hud) = game.hud.as_mut() {
            for line in &lines {
                hud.print(line.as_bytes());
            }
        }
    }

    pub(in crate::tfl) fn restore_failed(&mut self, error: String) {
        tracing::error!("TFL menus: the save didn't restore: {error}");
        self.load = LoadFlow::Idle;
        self.end_live_game();
        self.game = None;
        #[cfg(not(target_arch = "wasm32"))]
        let message = error.clone();
        crate::crash_report::record_sim_stop("tfl_restore_failed", &error, None);
        crate::crash_report::enter_menu("tfl");
        if let Some(menus) = self.menus.as_mut() {
            menus.clear_held_input();
            menus
                .session
                .game_event(mandrake_session::GameEvent::LoadFailed(error));
            menus.dialogs.reset();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if crate::folder_picker::allows_native_dialogs(&self.args) {
            crate::folder_picker::show_error_dialog("Failed to load level", &message);
        }
    }

    pub(in crate::tfl) fn launch(&mut self, launch: TflLaunch) {
        let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::TflLoad);
        if let TflLaunch::Net(mesh) = launch {
            self.launch_network_game(mesh);
            return;
        }
        let Some(menus) = self.menus.as_mut() else {
            return;
        };
        let Some(dir) = menus.session.tfl().map(|t| t.game_dir.clone()) else {
            return;
        };
        let active_plugin = menus
            .session
            .tfl()
            .and_then(|t| t.active_plugin.clone())
            .or_else(|| resolve_cli_tfl_plugin(&dir, &self.args));
        let plugin_path = active_plugin.as_ref().map(|p| p.path.as_path());
        let plugin_checksum = active_plugin.as_ref().map(|p| p.checksum);
        let active_tags = menus
            .session
            .tfl()
            .map(|t| std::sync::Arc::clone(&t.archive))
            .or_else(|| self.tfl_tags.clone());
        if let Some(tags) = active_tags.as_ref() {
            self.quit_cache.sync_tags(std::sync::Arc::clone(tags));
        }
        let loaded = match &launch {
            TflLaunch::Quit => {
                println!("TFL menus: Quit");
                self.exit = true;
                return;
            }
            TflLaunch::Net(_) => unreachable!("launched above"),
            TflLaunch::Level { .. } | TflLaunch::Restore(_) => {
                let started = match &launch {
                    TflLaunch::Level { level, difficulty } => {
                        println!("TFL menus: level {level} at difficulty {difficulty}");
                        load_tfl_map_with_plugin(
                            &dir,
                            None,
                            Some(level.as_str().trim_end()),
                            plugin_path,
                        )
                        .map(|mut map| {
                            let mut game = tfl_live::film::SoloGame::now(*level, *difficulty);
                            let script = tfl_live::LiveScript::from_env(*level);
                            if let Some(s) = &script {
                                game.seed = s.seed;
                                game.difficulty = s.difficulty;
                            }
                            let carry = tfl_menu::carry(&menus.session);
                            let (mut live, replay) = tfl_live::TflLive::start_with_plugin(
                                &dir,
                                &mut map,
                                game,
                                &carry,
                                plugin_path,
                                plugin_checksum,
                            );
                            if let Some(s) = script {
                                live.follow(s);
                            }
                            (map, live, replay, None)
                        })
                    }
                    TflLaunch::Restore(path) => {
                        println!("TFL menus: restoring {}", path.display());
                        tfl_live::save::read_save_bytes(path)
                            .ok()
                            .and_then(|b| tfl_live::save::TflSave::from_bytes(&b))
                            .and_then(|saved| saved.game().map(|g| (saved, g)))
                            .ok_or_else(|| anyhow::anyhow!("{} isn't a TFL save", path.display()))
                            .and_then(|(saved, game)| {
                                let mut map = load_tfl_map_with_plugin(
                                    &dir,
                                    None,
                                    Some(game.mesh.as_str().trim_end()),
                                    plugin_path,
                                )?;
                                let (live, replay, end) =
                                    tfl_live::TflLive::begin_restore_with_plugin(
                                        &dir,
                                        &mut map,
                                        &saved,
                                        plugin_path,
                                        plugin_checksum,
                                    )
                                    .map_err(anyhow::Error::msg)?;
                                Ok((map, live, replay, Some((saved.carry(), end))))
                            })
                    }
                    _ => unreachable!("matched above"),
                };
                match started {
                    Ok((map, mut live, replay, restored)) => {
                        let (level, difficulty) = (live.game.mesh, live.game.difficulty);
                        let restoring = restored.map(|(carry, end)| {
                            menus.session.tfl_restored(Box::new(carry));
                            end
                        });
                        live.record_to(tfl_live::our_films_dir());
                        menus.sound.stop();
                        let mut view = GameView::new_with_tags(
                            &self.args,
                            &self.view,
                            map,
                            replay,
                            active_tags.clone(),
                        );
                        view.live = Some(Live::start(
                            &view,
                            LiveGame::Solo(live),
                            &self.args,
                            self.audio.clone(),
                            (level, difficulty),
                        ));
                        view.film.theater = None;
                        view.film.end_tick = None;
                        view.save.restoring = restoring;
                        self.game = Some(view);
                        tfl_menu::list_saves(
                            &mut menus.session,
                            tfl_live::save::saves_dir().as_deref(),
                        );
                        self.sync_tfl_map_console_cvars();
                        self.keys = HeldKeys::default();
                        self.last_tick = Instant::now();
                        return;
                    }
                    Err(e) => Err(e),
                }
            }
            TflLaunch::Film(path) => {
                println!("TFL menus: replaying {}", path.display());
                load_tfl_map_with_plugin(&dir, Some(path), None, plugin_path).map(|m| {
                    let replay = TflReplay::new_as_with_plugin(&dir, &m, 0, plugin_path);
                    (m, replay)
                })
            }
        };
        match loaded {
            Ok((map, replay)) => {
                menus.sound.stop();
                self.game = Some(GameView::new_with_tags(
                    &self.args,
                    &self.view,
                    map,
                    replay,
                    active_tags,
                ));
                self.sync_tfl_map_console_cvars();
                self.keys = HeldKeys::default();
                self.last_tick = Instant::now();
            }
            Err(e) => {
                let message = format!("{e:#}");
                tracing::error!("TFL menus: {message}");
                crate::crash_report::record_sim_stop("tfl_load_failed", &message, None);
                menus
                    .session
                    .game_event(mandrake_session::GameEvent::LoadFailed(message.clone()));
                menus.dialogs.reset();
                #[cfg(not(target_arch = "wasm32"))]
                if crate::folder_picker::allows_native_dialogs(&self.args) {
                    crate::folder_picker::show_error_dialog("Failed to load level", &message);
                }
            }
        }
    }

    pub(in crate::tfl) fn launch_network_game(&mut self, mesh: FourCC) {
        let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::TflLoad);
        let Some(menus) = self.menus.as_mut() else {
            return;
        };
        let Some(dir) = menus.session.tfl().map(|t| t.game_dir.clone()) else {
            return;
        };
        println!("TFL menus: the network game's map {mesh}");
        match menus.net.take_game(&self.args, &dir) {
            Ok((net, map, replay)) => {
                menus.sound.stop();
                menus
                    .session
                    .game_event(mandrake_session::GameEvent::Loaded);
                menus.drain_metaserver_requests();
                menus
                    .report_metaserver_game_started(replay.as_ref().and_then(TflReplay::sim), &net);
                let active_tags = menus
                    .session
                    .tfl()
                    .map(|t| std::sync::Arc::clone(&t.archive))
                    .or_else(|| self.tfl_tags.clone());
                if let Some(tags) = active_tags.as_ref() {
                    self.quit_cache.sync_tags(std::sync::Arc::clone(tags));
                }
                self.game = Some(GameView::new_with_tags(
                    &self.args,
                    &self.view,
                    map,
                    replay,
                    active_tags,
                ));
                self.sync_tfl_map_console_cvars();
                self.start_network_game(net);
            }
            Err(e) => {
                let message = format!("{e:#}");
                tracing::error!("TFL menus: the network game's map: {message}");
                crate::crash_report::record_sim_stop("tfl_net_load_failed", &message, None);
                menus
                    .session
                    .game_event(mandrake_session::GameEvent::LoadFailed(message.clone()));
                let _ = menus.pump(None);
                menus.dialogs.reset();
                #[cfg(not(target_arch = "wasm32"))]
                if crate::folder_picker::allows_native_dialogs(&self.args) {
                    crate::folder_picker::show_error_dialog("Failed to load level", &message);
                }
            }
        }
    }

    pub(in crate::tfl) fn net_game_to_menus(
        &mut self,
        report: Option<mandrake_session::PostgameReport>,
    ) {
        let Some(menus) = self.menus.as_mut() else {
            return;
        };
        let Some(mut live) = self.game.as_mut().and_then(|g| g.live.take()) else {
            return;
        };
        live.sound.stop();
        let LiveGame::Net(net) = live.game else {
            return;
        };
        let game = self.game.take();
        if let Some(sim) = game
            .as_ref()
            .and_then(|g| g.replay.as_ref())
            .and_then(TflReplay::sim)
        {
            menus.report_metaserver_game_score(sim, &net);
        }
        menus.clear_held_input();
        menus.dialogs.reset();
        menus.net.hold(net);
        if let Some(report) = report {
            let next = game.as_ref().and_then(|g| {
                let header = g
                    .map
                    .tag(b"mesh", g.map.mesh.mesh_id)
                    .and_then(|d| tfl_menu::TflLevelHeader::from_mesh(&d))?;
                match report.end_code {
                    1 => header.next,
                    2 => header.alternative,
                    _ => None,
                }
            });
            if let Some(next) =
                next.filter(|&n| Some(n) != game.as_ref().map(|g| g.map.mesh.mesh_id))
            {
                println!("TFL network game: the next map is {next}");
                menus.session.game_event(mandrake_session::GameEvent::Net(
                    mandrake_session::net::NetEvent::NextMap(next),
                ));
            }
            menus
                .session
                .game_event(mandrake_session::GameEvent::MapOver {
                    report,
                    veterans: Vec::new(),
                });
        } else {
            println!("TFL network game: back to the menus");
        }
        let _ = menus.pump(None);
        menus.drain_metaserver_requests();
    }

    pub(in crate::tfl) fn finish_game(&mut self) {
        let net = self
            .game
            .as_mut()
            .and_then(|g| g.live.as_mut())
            .and_then(|l| l.game.net_mut());
        let menus_net = self.menus.is_some();
        if let Some(net) = net {
            if net.reported && !menus_net {
                if net.may_leave() {
                    self.end_live_game();
                    self.exit = true;
                }
                return;
            }
            net.reported = true;
        }
        let is_net = self
            .game
            .as_ref()
            .and_then(|g| g.live.as_ref())
            .is_some_and(|l| l.game.is_net());
        let carry = self
            .game
            .as_mut()
            .filter(|g| g.live.is_some())
            .and_then(|g| g.replay.as_mut())
            .and_then(TflReplay::sim_mut)
            .map(|sim| {
                let stats = sim.epilogue().ok().flatten();
                (stats, tfl_live::TflCarry::at_map_end(sim))
            });
        let Some(game) = self.game.as_ref() else {
            return;
        };
        let tick = game.replay.as_ref().map_or(0, TflReplay::tick);
        let reason = game
            .replay
            .as_ref()
            .and_then(TflReplay::sim)
            .map_or(0, |s| s.map_actions.game.end_reason);
        let alternative = game
            .map
            .tag(b"mesh", game.map.mesh.mesh_id)
            .and_then(|d| tfl_menu::TflLevelHeader::from_mesh(&d))
            .is_some_and(|h| h.alternative.is_some());
        let word = match reason {
            0 => "no end",
            _ => crate::carnage_report::result_word(reason, alternative),
        };
        println!(
            "TFL game over at tick {tick}: {word} (end code {reason}) on {}",
            game.map.mesh_name
        );
        let live = game.live.as_ref().map(|l| (l.level, l.difficulty));
        let level = live.map_or(game.map.mesh.mesh_id, |l| l.0);
        let difficulty = live.map_or(0, |l| l.1);
        let sim = game.replay.as_ref().and_then(TflReplay::sim);
        let pages = sim
            .filter(|s| is_net || s.game_options & mandrake_common::game_options::COOPERATIVE == 0)
            .and_then(|s| tfl_menu::carnage_pages(&game.map.archive, s));
        let make_report = |film: bool, report_pages| mandrake_session::PostgameReport {
            map: mandrake_session::Text(game.map.mesh_name.clone().into_bytes()),
            result_word: mandrake_session::Text(word.as_bytes().to_vec()),
            end_tick: tick as i32,
            end_code: reason,
            film,
            pages: report_pages,
            ..mandrake_session::PostgameReport::default()
        };
        let film_report =
            (live.is_none() && pages.is_some()).then(|| make_report(true, pages.clone()));
        let (stats, carry) = match carry {
            Some((stats, carry)) => (stats, Some(carry)),
            None => (
                game.replay
                    .as_ref()
                    .and_then(TflReplay::sim)
                    .and_then(|s| s.epilogue().ok().flatten()),
                None,
            ),
        };
        if let Some(stats) = &stats {
            let page = tfl_menu::epilogue_page(&game.map.archive, level, difficulty, stats);
            let mut out = std::io::stdout().lock();
            let _ = crate::carnage_report::write_epilogue(&mut out, &page);
        }
        if is_net {
            if menus_net {
                let mut report = make_report(false, pages);
                if let (Some(stats), Some(menus)) = (&stats, self.menus.as_ref())
                    && let Some(tfl) = menus.session.tfl()
                {
                    report.epilogue = Some(tfl_menu::epilogue_page(
                        &tfl.archive,
                        level,
                        difficulty,
                        stats,
                    ));
                }
                self.net_game_to_menus(Some(report));
            }
            return;
        }
        let now = self.load_clock();
        match (live, self.menus.is_some()) {
            (Some((level, difficulty)), true) => {
                self.end_live_game();
                self.game = None;
                let menus = self.menus.as_mut().expect("the menus");
                menus.clear_held_input();
                menus.dialogs.reset();
                match carry {
                    Some(Ok(carry)) => menus.session.tfl_map_over(Box::new(carry)),
                    Some(Err(stop)) => {
                        tracing::error!("TFL game: the veterans weren't kept: {stop}")
                    }
                    None => {}
                }
                let page = stats
                    .as_ref()
                    .zip(menus.session.tfl())
                    .map(|(s, tfl)| tfl_menu::epilogue_page(&tfl.archive, level, difficulty, s));
                menus
                    .session
                    .tfl_level_over(level, difficulty, reason, page);
                if let Some(launch) =
                    tfl_menu::take_launch(&mut menus.session, menus.progress.as_ref())
                {
                    self.load = LoadFlow::begin(launch, now);
                }
            }
            (None, true) => {
                let mut game = self.game.take();
                if let Some(sound) = game.as_mut().and_then(|g| g.film.sound.as_mut()) {
                    sound.stop();
                }
                if film_report.is_some() {
                    println!("TFL film: the carnage report (pocr)");
                    self.report_backdrop = game.map(|mut g| {
                        g.interp.hover_frames = false;
                        g.overlays.quit = None;
                        g
                    });
                }
                let menus = self.menus.as_mut().expect("the menus");
                menus.clear_held_input();
                menus.session.tfl_film_over(film_report);
                menus.dialogs.reset();
            }
            (_, false) => {
                self.end_live_game();
                self.exit = true;
            }
        }
    }

    pub(in crate::tfl) fn leave_game(&mut self) {
        self.end_live_game();
        self.game = None;
        match self.menus.as_mut() {
            Some(menus) => {
                menus.clear_held_input();
                menus.session.tfl_back_to_menu();
                menus.dialogs.reset();
                crate::crash_report::enter_menu("tfl");
            }
            None => self.exit = true,
        }
    }

    pub(in crate::tfl) fn end_live_game(&mut self) {
        let Some(live) = self.game.as_mut().and_then(|g| g.live.as_mut()) else {
            return;
        };
        live.sound.stop();
        let LiveGame::Solo(solo) = &mut live.game else {
            if let Some(LiveGame::Net(net)) = self
                .game
                .as_mut()
                .and_then(|g| g.live.take())
                .map(|l| l.game)
            {
                net.leave();
            }
            return;
        };
        match solo.write_film() {
            Some(Ok(path)) => println!(
                "TFL game: ended at tick {}; recorded as {}",
                solo.tick(),
                path.display()
            ),
            Some(Err(e)) => tracing::error!("TFL game: the film wasn't saved: {e}"),
            None => tracing::error!("TFL game: no folder for the film"),
        }
    }
}
