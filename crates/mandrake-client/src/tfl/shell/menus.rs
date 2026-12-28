use super::*;

pub(in crate::tfl) struct Menus {
    pub(in crate::tfl) session: mandrake_session::Session,
    pub(in crate::tfl) progress: Option<ProgressFile>,
    pub(in crate::tfl) dialogs: TflDialogs,
    pub(in crate::tfl) sound: MenuSound,
    pub(in crate::tfl) events: Vec<UiEvent>,
    pub(in crate::tfl) clock: Instant,
    pub(in crate::tfl) modifiers: ModifiersState,
    pub(in crate::tfl) g_held: bool,
    pub(in crate::tfl) gpu: Option<MenuGpu>,
    pub(in crate::tfl) audio: Option<AudioLink>,
    pub(in crate::tfl) cutscene_hd: bool,
    pub(in crate::tfl) movie: Option<MoviePlaying>,
    pub(in crate::tfl) on_black: bool,
    pub(in crate::tfl) pending: Option<TflLaunch>,
    pub(in crate::tfl) net: crate::tfl_net::menu::TflMenuNet,
    pub(in crate::tfl) metaserver: crate::metaserver::MetaserverConnection,
    pub(in crate::tfl) metaserver_waker_set: bool,
    pub(in crate::tfl) active_metaserver_game_id: u32,
    pub(in crate::tfl) metaserver_user_id: u32,
    pub(in crate::tfl) score_reported_for_match: bool,
    pub(in crate::tfl) metaserver_settings: mandrake_session::MetaserverSettings,
    pub(in crate::tfl) disk_metaserver_host_override: Option<String>,
    pub(in crate::tfl) cli_metaserver_host: Option<String>,
    pub(in crate::tfl) startup_flow: StartupFlow,
    pub(in crate::tfl) game_dir: std::path::PathBuf,
}

pub(in crate::tfl) struct MoviePlaying {
    pub(in crate::tfl) movie: TflMovie,
    pub(in crate::tfl) film: Option<Cutscene>,
}

pub(in crate::tfl) type MenuGpu = mandrake_render::MenuCanvasGpu;

impl Menus {
    pub(in crate::tfl) fn new(
        game_dir: &std::path::Path,
        args: &Args,
        audio: Option<AudioLink>,
        tfl_tags: Option<std::sync::Arc<mandrake_tag::TagArchive>>,
    ) -> anyhow::Result<Self> {
        Self::new_with_net_profile(
            game_dir,
            args,
            audio,
            tfl_tags,
            crate::settings::user_net_profile_path(),
        )
    }

    pub(in crate::tfl) fn new_with_net_profile(
        game_dir: &std::path::Path,
        args: &Args,
        audio: Option<AudioLink>,
        tfl_tags: Option<std::sync::Arc<mandrake_tag::TagArchive>>,
        net_profile_path: Option<std::path::PathBuf>,
    ) -> anyhow::Result<Self> {
        let base_archive = match tfl_tags {
            Some(tags) => tags,
            None => std::sync::Arc::new(
                mandrake_tag::tag_files::open_tfl_tags(game_dir)
                    .map_err(|e| anyhow::anyhow!("TFL tags in {}: {e}", game_dir.display()))?,
            ),
        };
        let (mut session, progress) = tfl_menu::open_session_with_archive(
            game_dir,
            std::sync::Arc::clone(&base_archive),
            tfl_live::our_films_dir(),
            crate::user_dirs::config_file(tfl_menu::TFL_PROGRESS_FILE),
        );
        if let Some(plugin) = resolve_cli_tfl_plugin(game_dir, args) {
            if !session
                .tfl_external_plugins()
                .iter()
                .any(|p| p.checksum == plugin.checksum)
            {
                let mut plugins = session.tfl_external_plugins().to_vec();
                plugins.push(plugin.clone());
                session.set_tfl_external_plugins(plugins);
            }
            if session.select_tfl_plugin(plugin.checksum) {
                info!(
                    "TFL: activated external plugin '{}' ({:08x})",
                    plugin.name, plugin.checksum
                );
            } else {
                tracing::warn!(
                    plugin = %plugin.name,
                    checksum = format_args!("{:08x}", plugin.checksum),
                    "TFL: failed to activate --tfl-plugin; continuing with stock tags"
                );
            }
        }
        let archive = session
            .tfl()
            .map(|t| std::sync::Arc::clone(&t.archive))
            .unwrap_or_else(|| std::sync::Arc::clone(&base_archive));
        println!(
            "TFL menus: the main menu (the splash and the intro aren't shown: TFL 1.5 goes \
             straight to the main menu on this install)"
        );
        let audio = audio.filter(|_| !args.mute);
        let audio_for_movies = audio.clone();
        let interface = crate::interface_config::load(args.conf.as_deref(), false)
            .with_cutscene_hd(args.cutscene_hd.map(|hd| hd == crate::args::CutsceneHd::On));
        let cutscene_hd = interface.cutscene_hd;
        let flags = crate::app::sound::sound_preference_flags(&args.archive);
        session.tfl_set_menu_music(flags & NO_MENU_MUSIC == 0);
        if let Some((level, code)) = std::env::var("M2_TFL_EPILOGUE")
            .ok()
            .and_then(|v| v.split_once(':').map(|(l, c)| (l.to_owned(), c.to_owned())))
            && let (Ok(level), Ok(code)) = (<[u8; 4]>::try_from(level.as_bytes()), code.parse())
        {
            println!(
                "TFL menus: M2_TFL_EPILOGUE: {} ended with code {code}",
                FourCC(level)
            );
            let difficulty = session.tfl().map_or(2, |t| t.prefs.difficulty);
            session.tfl_level_over(FourCC(level), difficulty, code, None);
        }
        if let Some(level) = &args.play {
            session
                .tfl_walk_to_level(level, args.difficulty)
                .map_err(anyhow::Error::msg)?;
        }
        tfl_menu::list_saves(&mut session, tfl_live::save::saves_dir().as_deref());
        let pending = tfl_menu::take_launch(&mut session, progress.as_ref());
        let saved_metaserver = match net_profile_path.as_deref() {
            Some(p) if crate::settings::user_net_profile_path().as_deref() == Some(p) => {
                crate::settings::load_user_tfl_metaserver_settings()
            }
            Some(p) => crate::settings::load_tfl_metaserver_settings(p),
            None => Ok(mandrake_session::MetaserverSettings::default()),
        }
        .unwrap_or_else(|err| {
            tracing::warn!("settings: TFL metaserver settings were not loaded: {err}");
            mandrake_session::MetaserverSettings::default()
        });
        let disk_metaserver_host_override = saved_metaserver.host_override.clone();
        let cli_metaserver_host = normalize_cli_host_override(args.metaserver_host.as_deref());
        let ms_config = crate::tfl::metaserver::discover_tfl_metaserver_config_in_dir(
            game_dir,
            &archive,
            saved_metaserver,
            args.metaserver_plugin.as_deref(),
            cli_metaserver_host.as_deref(),
        );
        let room_art = crate::tfl::metaserver::read_tfl_metaserver_room_art(
            game_dir,
            ms_config.active_plugin.as_deref(),
        );
        session.enable_metaserver(ms_config);
        let metaserver_settings = session.metaserver_settings().cloned().unwrap_or_default();
        let net_settings = match net_profile_path.as_deref() {
            Some(p) if crate::settings::user_net_profile_path().as_deref() == Some(p) => {
                crate::settings::load_user_tfl_net_settings().ok()
            }
            Some(p) => crate::settings::load_tfl_net_settings(p).ok(),
            None => None,
        }
        .unwrap_or_else(crate::settings::net_defaults);
        let initial_game_name = crate::metaserver::default_metaserver_game_name(&net_settings);
        let mut dialogs = TflDialogs::with_shared_archive(std::sync::Arc::clone(&archive));
        dialogs.set_metaserver_room_art(room_art);
        dialogs.set_metaserver_settings(Some(metaserver_settings.clone()));
        dialogs.set_metaserver_host_port(net_settings.port);
        dialogs.set_metaserver_game_name(initial_game_name.clone());
        let wire_mode = if args.tfl_15_wire {
            mandrake_net::tfl::TflWireMode::Stock15
        } else {
            mandrake_net::tfl::TflWireMode::Mandrake
        };
        let mut net = crate::tfl_net::menu::TflMenuNet::new_with_options(
            std::sync::Arc::clone(&archive),
            true,
            net_profile_path.clone(),
            Some(game_dir.to_path_buf()),
            wire_mode,
            cli_metaserver_host.clone(),
        );
        net.set_host_defaults(net_settings.port, initial_game_name.clone());
        net.set_bot_overrides(args.bot_params.clone(), args.bot_policy.clone());
        net.set_metaserver_startup_requested(StartupFlow::suppresses_auto_server_or_intro(args));
        if !std::sync::Arc::ptr_eq(&archive, &base_archive) {
            net.set_base_archive(base_archive);
        }
        let startup_flow = StartupFlow::arm(
            args,
            &mut session,
            &metaserver_settings,
            initial_game_name,
            net_settings.port,
            net_profile_path.as_deref(),
        );
        Ok(Self {
            session,
            progress,
            dialogs,
            sound: MenuSound::tfl(
                audio,
                archive,
                crate::clock::SystemTime::now()
                    .duration_since(crate::clock::UNIX_EPOCH)
                    .map_or(0, |d| d.subsec_nanos()),
            ),
            events: Vec::new(),
            clock: Instant::now(),
            modifiers: ModifiersState::empty(),
            g_held: false,
            gpu: None,
            audio: audio_for_movies,
            cutscene_hd,
            movie: None,
            on_black: false,
            pending,
            net,
            metaserver: crate::metaserver::MetaserverConnection::new(),
            metaserver_waker_set: false,
            active_metaserver_game_id: 0,
            metaserver_user_id: 0,
            score_reported_for_match: false,
            metaserver_settings,
            disk_metaserver_host_override,
            cli_metaserver_host,
            startup_flow,
            game_dir: game_dir.to_path_buf(),
        })
    }

    pub(in crate::tfl) fn ensure_waker(&mut self, waker: mandrake_net::transport::Waker) {
        if !self.metaserver_waker_set {
            self.metaserver.set_waker(Some(waker.clone()));
            self.net.set_waker(Some(waker));
            self.metaserver_waker_set = true;
        }
    }

    pub(in crate::tfl) fn metaserver_step(
        &mut self,
        mut game: Option<&mut crate::tfl_net::TflNetWindow>,
    ) -> Option<TflLaunch> {
        let mut launch = None;
        let incoming = self.metaserver.poll();
        for event in incoming {
            update_metaserver_user_id(&mut self.metaserver_user_id, &event);
            self.session.metaserver_event(event);
            launch = self.pump(game.as_deref_mut()).or(launch);
        }
        let now_ms = self.now_ms();
        self.session
            .metaserver_action(mandrake_session::MetaserverAction::Tick { now_ms });
        launch = self.pump(game).or(launch);
        self.drain_metaserver_requests();
        launch
    }

    pub(in crate::tfl) fn drain_metaserver_requests(&mut self) {
        let Self {
            session,
            metaserver,
            active_metaserver_game_id,
            metaserver_user_id,
            score_reported_for_match,
            metaserver_settings,
            disk_metaserver_host_override,
            cli_metaserver_host,
            dialogs,
            game_dir,
            #[cfg(not(target_arch = "wasm32"))]
            net,
            ..
        } = self;
        let mut runtime = MenuMetaserverRuntime {
            conn: metaserver,
            active_game_id: active_metaserver_game_id,
            user_id: metaserver_user_id,
            score_reported_for_match,
            recording_stream: None,
            log_prefix: "TFL metaserver",
        };
        runtime.drain_session_requests(session, |special| match special {
            ShellMetaserverRequest::SwitchPlugin(_) => {}
            ShellMetaserverRequest::SaveSettings(ms) => {
                *metaserver_settings = ms.clone();
                dialogs.set_metaserver_settings(Some(ms.clone()));
                let to_save = resolve_metaserver_settings_for_disk_save(
                    ms,
                    disk_metaserver_host_override,
                    cli_metaserver_host,
                );
                if let Err(err) =
                    crate::settings::save_user_tfl_metaserver_settings(&to_save, Some(game_dir))
                {
                    tracing::warn!("settings: TFL metaserver settings were not saved: {err}");
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            ShellMetaserverRequest::ProxyConnect {
                host,
                port,
                allow_private,
            } => {
                if !host.is_empty() && port != 0 {
                    net.start_proxy_peer(host, port, allow_private);
                }
            }
        });
    }

    pub(in crate::tfl) fn report_metaserver_game_started(
        &mut self,
        sim: Option<&mandrake_tfl_sim::TflSim>,
        net: &crate::tfl_net::TflNetWindow,
    ) {
        self.score_reported_for_match = false;
        if self.session.active_game_is_metaserver()
            && net.play.endpoint.as_host().is_some()
            && let Some(sim) = sim
        {
            let teams = crate::tfl::metaserver::tfl_game_player_teams_from_sim(
                self.active_metaserver_game_id,
                sim,
                Some(&net.play.new_game),
            );
            self.session.metaserver_event(
                mandrake_session::MetaserverSessionEvent::GamePlayerTeamsReady(teams),
            );
            self.drain_metaserver_requests();
        }
    }

    pub(in crate::tfl) fn report_metaserver_game_score(
        &mut self,
        sim: &mandrake_tfl_sim::TflSim,
        net: &crate::tfl_net::TflNetWindow,
    ) {
        let game_id = self.active_metaserver_game_id;
        let user_id = self.metaserver_user_id;
        if report_metaserver_score_once(
            &mut self.session,
            &mut self.score_reported_for_match,
            net.play.endpoint.as_host().is_some(),
            || {
                crate::tfl::metaserver::tfl_game_score_from_sim(
                    game_id,
                    sim,
                    Some(&net.play.new_game),
                    user_id,
                )
            },
        ) {
            self.drain_metaserver_requests();
        }
    }

    pub(in crate::tfl) fn pump(
        &mut self,
        game: Option<&mut crate::tfl_net::TflNetWindow>,
    ) -> Option<TflLaunch> {
        #[cfg(target_arch = "wasm32")]
        self.net
            .set_bridge_base(self.metaserver.bridge_base().map(str::to_owned));
        crate::tfl_net::menu::pump(
            &mut self.session,
            self.progress.as_ref(),
            &mut self.net,
            game,
        )
    }

    pub(in crate::tfl) fn clear_held_input(&mut self) {
        self.modifiers = ModifiersState::empty();
        self.g_held = false;
    }

    pub(in crate::tfl) fn movie_frame(&mut self, movie: TflMovie) -> Option<TflLaunch> {
        self.events.clear();
        let playing = match &mut self.movie {
            Some(p) if p.movie == movie => p,
            _ => {
                self.sound.stop();
                let film = self
                    .session
                    .tfl()
                    .and_then(|t| t.movie_data(movie.id))
                    .and_then(|data| {
                        Cutscene::from_data(
                            &format!("moov {}", movie.id),
                            data,
                            self.audio.clone(),
                            HdLookup::tfl_movie(movie.id, self.cutscene_hd),
                        )
                    });
                println!(
                    "TFL menus: movie {}{}{}",
                    movie.id,
                    if movie.skippable {
                        ""
                    } else {
                        " (can't be skipped)"
                    },
                    if film.is_none() { ": won't play" } else { "" }
                );
                self.movie.insert(MoviePlaying { movie, film })
            }
        };
        if let Some(film) = &mut playing.film {
            film.update(crate::clock::Instant::now());
            if !film.is_over() {
                return None;
            }
        }
        self.movie = None;
        println!("TFL menus: movie {} over", movie.id);
        self.session
            .game_event(mandrake_session::GameEvent::CutsceneOver);
        let launch = tfl_menu::take_launch(&mut self.session, self.progress.as_ref());
        self.on_black = launch.is_some();
        launch
    }

    pub(in crate::tfl) fn now_ms(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    pub(in crate::tfl) fn fade_sound(&mut self) {
        let now_ms = self.now_ms();
        self.sound.cue(
            mandrake_session::SoundCue::FadeOut {
                ticks: mandrake_dialogs::screens::campaign_end::SOUND_FADE_TICKS,
            },
            now_ms,
        );
    }

    pub(in crate::tfl) fn frame(&mut self) -> Option<TflLaunch> {
        if let Some(launch) = self.pending.take() {
            return Some(launch);
        }
        if let mandrake_session::Screen::Cutscene(mandrake_session::Cutscene {
            movie: Some(movie),
            ..
        }) = self.session.screen()
        {
            return self.movie_frame(*movie);
        }
        self.net.step(&mut self.session);
        if self
            .startup_flow
            .dispatch_pending_session(&mut self.session)
        {
            self.drain_metaserver_requests();
        }
        if let Some(launch) = self.pump(None) {
            self.drain_metaserver_requests();
            return Some(launch);
        }
        if let Some(launch) = self.metaserver_step(None) {
            return Some(launch);
        }
        self.dialogs.set_metaserver_host_port(self.net.host_port());
        self.dialogs
            .set_metaserver_game_name(self.net.host_game_name().clone());
        let now_ms = self.now_ms();
        self.sound.update(now_ms);
        let input = MenuInput {
            events: &self.events,
            now_ms,
            shift: self.modifiers.shift_key(),
            ctrl: self.modifiers.control_key(),
            g_held: self.g_held,
            music_busy: self.sound.busy(),
        };
        let out = self.dialogs.frame(&self.session, &input);
        self.events.clear();
        for cue in out.sounds {
            self.sound.cue(cue, now_ms);
        }
        for url in out.clicked_urls {
            if let Err(err) = crate::metaserver::open_url(&url) {
                tracing::warn!("TFL metaserver: {err}");
            }
        }
        for action in out.metaserver_actions {
            note_metaserver_action_for_cli_override(&action, &mut self.cli_metaserver_host);
            self.session.metaserver_action(action);
            if let Some(launch) = self.pump(None) {
                self.drain_metaserver_requests();
                return Some(launch);
            }
        }
        self.drain_metaserver_requests();
        for action in out.actions {
            self.session.act(action);
            if let Some(launch) = self.pump(None) {
                self.drain_metaserver_requests();
                return Some(launch);
            }
        }
        self.drain_metaserver_requests();
        None
    }
}
