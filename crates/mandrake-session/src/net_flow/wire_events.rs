use super::{LobbyView, NETWORK_SAVE_NAME, NetState, back_log_notices};
use crate::action::Request;
use crate::metaserver::MetaserverSession;
use crate::net::{
    CODE_MIDGAME, CODE_START, ChatLine, FORCED_RESTART, GAME_STARTED, GameDescription, GameKind,
    JoinFailed, JoinFailure, NetEvent, NetNotice, NetRequest, may_change_options, missing_plugins,
    tfl_data_text,
};
use crate::session::{OpenOverlay, RESTORE_TICKS_PER_STEP, Session, State};
use crate::text::Text;

impl Session {
    pub(in crate::session) fn joining_net_event(&mut self, event: NetEvent) -> Option<NetEvent> {
        let State::Net(NetState::Joining(joining, wait)) = &mut self.state else {
            return Some(event);
        };
        match event {
            NetEvent::Joined { id } => {
                joining.id = Some(id);
                self.try_enter_lobby();
            }
            NetEvent::Description(description) => {
                wait.description = Some(*description);
                self.try_enter_lobby();
            }
            NetEvent::Player(player) => {
                match wait.players.iter_mut().find(|p| p.net_id == player.net_id) {
                    Some(p) => *p = *player,
                    None => wait.players.push(*player),
                }
            }
            NetEvent::PlayerLeft { id } => {
                wait.players.retain(|p| p.net_id != id);
            }
            NetEvent::BadDescription => {
                self.join_failed(JoinFailure::InvalidGame, Text::default());
            }
            NetEvent::Denied(reason) => {
                self.join_failed(JoinFailure::Denied(reason), Text::default());
            }
            NetEvent::TimedOut => {
                self.join_failed(JoinFailure::TimedOut, Text::default());
            }
            NetEvent::Unreachable { error } => {
                self.join_failed(JoinFailure::Unreachable(error), Text::default());
            }
            NetEvent::Unresolved => {
                tracing::info!("session: the address didn't resolve");
                let direct = joining.direct;
                self.net_push(NetRequest::Leave);
                self.leave_net_game();
                if !self.finish_net_game_return() {
                    self.state = if direct {
                        State::MainMenu
                    } else {
                        State::Net(self.host_or_join())
                    };
                }
            }
            NetEvent::Owner => wait.owner = true,
            NetEvent::DownloadsFrom(url) => wait.downloads = Some(url),
            NetEvent::HostLost => self.join_failed(JoinFailure::HostLost, Text::default()),
            NetEvent::Midgame(_) => self.join_failed(JoinFailure::InProgress, Text::default()),
            other => return Some(other),
        }
        None
    }

    pub(in crate::session) fn host_lost_net_event(&mut self) {
        match &mut self.state {
            State::Playing(_) => {
                if let Some(net) = &mut self.net {
                    net.host_lost = true;
                }
            }
            State::Net(NetState::Active(net, LobbyView::EndBarrier)) => {
                net.host_lost = true;
                self.end_barrier_done();
            }
            State::Net(NetState::Active(_, LobbyView::Postgame(_))) => {
                tracing::info!("session: the host left endi: the main menu");
                self.host_lost_in_endi();
            }
            State::Net(NetState::Active(_, LobbyView::Lobby | LobbyView::GameOptions(_))) => {
                tracing::info!("session: the host left the lobby: the main menu");
                self.net_push(NetRequest::Leave);
                self.leave_net_game();
                if !self.finish_net_game_return() {
                    self.state = State::MainMenu;
                }
            }
            State::Loading(_) => {
                let loaded = self.net.as_mut().is_some_and(|net| {
                    net.host_lost = true;
                    net.loaded
                });
                if loaded {
                    self.endi_disconnected();
                } else {
                    tracing::info!("session: the host left in the load: endi once it's loaded");
                }
            }
            state => {
                if matches!(
                    state,
                    State::Net(NetState::Active(_, LobbyView::Downloading(_)))
                ) {
                    self.net_push(NetRequest::CancelDownload);
                }
                self.net_push(NetRequest::Leave);
                self.leave_net_game();
                if !self.finish_net_game_return() {
                    self.state = State::Net(NetState::Notice(NetNotice::HostLost));
                }
            }
        }
    }

    pub(in crate::session) fn net_event(&mut self, event: NetEvent) {
        let Some(event) = self.joining_net_event(event) else {
            return;
        };
        if matches!(event, NetEvent::HostLost) && self.net_game().is_some() {
            self.host_lost_net_event();
            return;
        }
        match event {
            NetEvent::Available(_) | NetEvent::Listening | NetEvent::HostFailed(_) => {
                self.handle_host_setup_event(event);
            }
            NetEvent::DownloadsFrom(_)
            | NetEvent::DownloadProgress(_)
            | NetEvent::DownloadDone(_)
            | NetEvent::Plugins(_) => {
                self.handle_download_and_plugins_event(event);
            }
            NetEvent::Midgame(_)
            | NetEvent::Configuration(_)
            | NetEvent::AllSynced
            | NetEvent::ForcedEnd(_)
            | NetEvent::NextMap(_)
            | NetEvent::SaveAllowed(_)
            | NetEvent::SaveRestoring { .. }
            | NetEvent::SaveRestored
            | NetEvent::GameOver
            | NetEvent::UnitTrading(_)
            | NetEvent::TradingOver => {
                self.handle_match_flow_event(event);
            }
            NetEvent::Description(description) if self.net_game().is_some() => {
                self.handle_description_event(*description);
            }
            NetEvent::GameDescribed(game) => match &mut self.state {
                State::Net(NetState::Active(_, LobbyView::GameOptions(o))) => {
                    o.details = Some(crate::screen::FilmDetails {
                        name: Text(o.description.game_name.clone()),
                        game: *game,
                    });
                }
                _ => {
                    if let Some(net) = self.net_game_mut() {
                        net.lobby.details = Some(crate::screen::FilmDetails {
                            name: Text(net.lobby.description.game_name.clone()),
                            game: *game,
                        });
                    } else {
                        tracing::debug!(
                            event = ?NetEvent::GameDescribed(game),
                            screen = self.state.name(),
                            "session: ignored"
                        );
                    }
                }
            },
            NetEvent::Owner
            | NetEvent::LocalNotice(_)
            | NetEvent::Chat { .. }
            | NetEvent::Standings(_)
            | NetEvent::BarrierWaiting(_)
            | NetEvent::VeteransSaved { .. }
            | NetEvent::VeteransLoaded { .. }
            | NetEvent::Latencies(_)
            | NetEvent::Player(_)
            | NetEvent::PlayerLeft { .. } => {
                self.handle_lobby_update_event(event);
            }
            event => {
                tracing::debug!(?event, screen = self.state.name(), "session: ignored");
            }
        }
    }

    fn handle_host_setup_event(&mut self, event: NetEvent) {
        match (&mut self.state, event) {
            (_, NetEvent::Available(networking)) => {
                self.main_menu.multiplayer = true;
                self.networking = Some(networking);
                self.recompute_metaserver_compatibility();
            }
            (State::Net(NetState::HostOrJoin(h)), NetEvent::Listening) if h.hosting => {
                self.set_lobby_view(LobbyView::Lobby);
                let meta = self
                    .net_game()
                    .map(|n| (n.lobby.description.clone(), n.lobby.metaserver_locked()));
                if let (Some(ms), Some((description, locked))) = (&mut self.metaserver, meta) {
                    ms.on_host_listening(&description, locked);
                }
            }
            (State::Net(NetState::HostOrJoin(h)), NetEvent::HostFailed(reason)) if h.hosting => {
                let is_meta = self
                    .metaserver
                    .as_ref()
                    .is_some_and(MetaserverSession::active_game_is_metaserver);
                if is_meta {
                    self.net = None;
                    if let Some(ms) = &mut self.metaserver {
                        ms.on_host_failed(reason);
                    }
                    self.state = State::MainMenu;
                } else {
                    h.hosting = false;
                    h.host_failed = Some(reason);
                    self.net = None;
                }
            }
            (state, event) => {
                tracing::debug!(?event, screen = state.name(), "session: ignored");
            }
        }
    }

    fn handle_download_and_plugins_event(&mut self, event: NetEvent) {
        match event {
            NetEvent::DownloadsFrom(url) => {
                if let Some(net) = self.net_game_mut() {
                    net.download_url = Some(url);
                } else {
                    tracing::debug!(
                        event = ?NetEvent::DownloadsFrom(url),
                        screen = self.state.name(),
                        "session: ignored"
                    );
                }
            }
            NetEvent::DownloadProgress(progress) => {
                if let State::Net(NetState::Active(_, LobbyView::Downloading(d))) = &mut self.state
                {
                    d.progress = progress;
                } else {
                    tracing::debug!(
                        event = ?NetEvent::DownloadProgress(progress),
                        screen = self.state.name(),
                        "session: ignored"
                    );
                }
            }
            NetEvent::DownloadDone(failed) => {
                if !matches!(
                    self.state,
                    State::Net(NetState::Active(_, LobbyView::Downloading(_)))
                ) {
                    tracing::debug!(
                        event = ?NetEvent::DownloadDone(failed),
                        screen = self.state.name(),
                        "session: ignored"
                    );
                    return;
                }
                if let Some(why) = &failed {
                    tracing::warn!(
                        "session: the download failed: {}",
                        String::from_utf8_lossy(&why.0)
                    );
                }
                let installed = self.effective_installed_plugins();
                let missing = self
                    .net_game()
                    .map(|n| missing_plugins(&n.lobby.description, &installed))
                    .unwrap_or_default();
                if missing.is_empty() {
                    tracing::info!("session: the game's plugins are all here now");
                    self.set_lobby_view(LobbyView::Lobby);
                    self.describe_net_game();
                    self.check_lobby_plugins();
                } else if self.game_kind == GameKind::Myth2
                    && let Some(net) = self.net_game()
                    && let Err(refusal) = crate::m3_in_m2::check_m3_net_plugins(
                        &net.lobby.description.plugins.0,
                        self.m3_in_m2_enabled,
                        self.m3_in_m2_catalog.as_ref(),
                    )
                {
                    self.set_lobby_view(LobbyView::LobbyFailed(JoinFailed {
                        reason: JoinFailure::InvalidGame,
                        text: refusal.join_notice(),
                    }));
                } else {
                    self.missing_or_download(missing);
                }
            }
            NetEvent::Plugins(plugins) => {
                tracing::info!(count = plugins.len(), "session: the plugins read again");
                if let Some(networking) = &mut self.networking {
                    networking.plugins = plugins;
                }
                let installed = self.effective_installed_plugins();
                if let State::Net(NetState::Active(net, LobbyView::MissingPlugins(missing))) =
                    &mut self.state
                {
                    *missing = missing_plugins(&net.lobby.description, &installed);
                }
                self.recompute_metaserver_compatibility();
            }
            event => {
                tracing::debug!(?event, screen = self.state.name(), "session: ignored");
            }
        }
    }

    fn handle_match_flow_event(&mut self, event: NetEvent) {
        match event {
            NetEvent::Midgame(start)
                if matches!(
                    &self.state,
                    State::Net(NetState::Active(net, LobbyView::Lobby)) if !net.lobby.host
                ) =>
            {
                tracing::info!("session: state {CODE_MIDGAME:#x}: the game is in play; joining it");
                self.start_net_load_from(Some(start));
            }
            NetEvent::Configuration(CODE_START) => match &mut self.state {
                State::Net(NetState::Active(_, LobbyView::Lobby)) => self.start_net_load(),
                State::Net(NetState::Active(_, LobbyView::Postgame(_))) => {
                    self.set_lobby_view(LobbyView::Lobby);
                    self.take_next_map();
                    let meta = self
                        .net_game()
                        .map(|n| (n.lobby.description.clone(), n.lobby.metaserver_locked()));
                    if let (Some(ms), Some((description, locked))) = (&mut self.metaserver, meta) {
                        ms.on_return_to_lobby_after_game(&description, locked);
                    }
                }
                State::Playing(_) | State::Net(NetState::Active(_, LobbyView::EndBarrier)) => {
                    if let Some(net) = self.net_game_mut()
                        && net.forced_end == FORCED_RESTART
                        && !net.lobby.host
                    {
                        net.start_heard = true;
                    } else {
                        tracing::debug!(
                            event = ?NetEvent::Configuration(CODE_START),
                            screen = self.state.name(),
                            "session: ignored"
                        );
                    }
                }
                state => {
                    tracing::debug!(
                        event = ?NetEvent::Configuration(CODE_START),
                        screen = state.name(),
                        "session: ignored"
                    );
                }
            },
            NetEvent::NextMap(mesh) => {
                let valid_state = matches!(
                    self.state,
                    State::Playing(_) | State::Net(NetState::Active(_, LobbyView::EndBarrier))
                );
                if valid_state
                    && let Some(net) = self.net_game_mut()
                    && matches!(
                        GameKind::of(&net.lobby.description),
                        GameKind::Tfl | GameKind::Myth3
                    )
                {
                    net.next_map = Some(mesh);
                } else {
                    tracing::debug!(
                        event = ?NetEvent::NextMap(mesh),
                        screen = self.state.name(),
                        "session: ignored"
                    );
                }
            }
            NetEvent::AllSynced => match &self.state {
                State::Loading(_) if self.net.as_ref().is_some_and(|n| n.loaded) => {
                    self.mission_advances = 0;
                    if let Some(net) = &mut self.net
                        && back_log_notices(self.game_kind)
                    {
                        net.lobby.chat.push(ChatLine::notice(GAME_STARTED));
                    }
                    self.requests.push(Request::BeginPlay);
                    self.state = State::Playing(None);
                }
                State::Net(NetState::Active(_, LobbyView::EndBarrier)) => self.end_barrier_done(),
                State::Playing(_) => {
                    if let Some(net) = &mut self.net {
                        net.end_synced = true;
                    }
                }
                state => {
                    tracing::debug!(
                        event = ?NetEvent::AllSynced,
                        screen = state.name(),
                        "session: ignored"
                    );
                }
            },
            NetEvent::ForcedEnd(kind) => match &self.state {
                State::Postgame(_) | State::Cutscene(..) | State::CampaignEnd(..)
                    if self.net.as_ref().is_some_and(|n| n.forced_end == 0) =>
                {
                    if let Some(net) = &mut self.net {
                        tracing::info!(kind, "session: the forced end came in the postgame");
                        net.forced_end = kind;
                        if let Some(line) = crate::net::forced_end_line(kind) {
                            net.lobby.chat.push(ChatLine::notice(line));
                        }
                    }
                    self.net_epilogue_opened();
                }
                State::Playing(_) => {
                    if let Some(net) = &mut self.net
                        && net.forced_end == 0
                    {
                        net.forced_end = kind;
                        if let Some(line) = crate::net::forced_end_line(kind) {
                            net.lobby.chat.push(ChatLine::notice(line));
                        }
                    }
                }
                state => {
                    tracing::debug!(
                        event = ?NetEvent::ForcedEnd(kind),
                        screen = state.name(),
                        "session: ignored"
                    );
                }
            },
            NetEvent::SaveAllowed(allowed) => {
                if let Some(net) = self.net_game_mut() {
                    net.save_allowed = allowed;
                }
            }
            NetEvent::SaveRestoring { ticks, end } if matches!(self.state, State::Playing(_)) => {
                if let Some(net) = &mut self.net {
                    let name = match (&net.saved_game, net.lobby.host) {
                        (Some(save), true) => save.name.clone(),
                        _ => Text(NETWORK_SAVE_NAME.to_vec()),
                    };
                    let steps = i64::from(end / RESTORE_TICKS_PER_STEP + 1);
                    let done = i64::from(ticks.div_ceil(RESTORE_TICKS_PER_STEP)).min(steps);
                    net.restoring = Some(crate::screen::Restoring {
                        name,
                        fraction: ((done << 8) / steps) as i16,
                        network: true,
                    });
                }
            }
            NetEvent::SaveRestored => {
                if let Some(net) = self.net_game_mut() {
                    net.restoring = None;
                }
            }
            NetEvent::GameOver if matches!(self.state, State::Playing(_)) => {
                if let Some(net) = &mut self.net {
                    net.game_over = true;
                }
            }
            NetEvent::UnitTrading(trading) => {
                if let State::Playing(overlay @ None) = &mut self.state {
                    *overlay = Some(OpenOverlay::UnitTrading(*trading));
                } else {
                    tracing::debug!(
                        event = ?NetEvent::UnitTrading(trading),
                        screen = self.state.name(),
                        "session: ignored"
                    );
                }
            }
            NetEvent::TradingOver => {
                if let State::Playing(overlay @ Some(OpenOverlay::UnitTrading(_))) = &mut self.state
                {
                    if let Some(OpenOverlay::UnitTrading(trading)) = overlay.take() {
                        self.net_push(NetRequest::TradeUnits(trading.counts));
                    }
                } else {
                    tracing::debug!(
                        event = ?NetEvent::TradingOver,
                        screen = self.state.name(),
                        "session: ignored"
                    );
                }
            }
            event => {
                tracing::debug!(?event, screen = self.state.name(), "session: ignored");
            }
        }
    }

    fn handle_description_event(&mut self, description: GameDescription) {
        let is_joiner = self.net_game().is_some_and(|n| !n.lobby.host);
        if self.game_kind == GameKind::Tfl && is_joiner {
            let host_archive = mandrake_net::tfl::archive_checksum(&description);
            if host_archive != self.tfl_data[0] {
                self.set_lobby_view(LobbyView::LobbyFailed(JoinFailed {
                    reason: JoinFailure::InvalidGame,
                    text: tfl_data_text(mandrake_net::tfl::DataMismatch::Archive {
                        host: host_archive,
                        ours: self.tfl_data[0],
                    }),
                }));
                return;
            }
            if description.field_230 != self.tfl_data[1]
                && !self.switch_tfl_plugin(description.field_230)
            {
                self.set_lobby_view(LobbyView::LobbyFailed(JoinFailed {
                    reason: JoinFailure::InvalidGame,
                    text: tfl_data_text(mandrake_net::tfl::DataMismatch::Plugin {
                        host: description.field_230,
                        ours: self.tfl_data[1],
                    }),
                }));
                return;
            }
        } else if self.game_kind == GameKind::Tfl && description.field_230 != self.tfl_data[1] {
            let _ = self.switch_tfl_plugin(description.field_230);
        }
        let mut host_desc_changed = false;
        if let Some(net) = self.net_game_mut() {
            let prev = net.lobby.description.clone();
            net.lobby.description = description;
            net.lobby.refresh();
            host_desc_changed = net.lobby.host && net.lobby.description != prev;
        }
        self.describe_net_game();
        if host_desc_changed {
            self.sync_metaserver_hosted_game();
        }
        if matches!(
            self.state,
            State::Net(NetState::Active(_, LobbyView::MissingPlugins(_)))
        ) && let Some(net) = self.net_game()
        {
            if self.game_kind == GameKind::Myth2
                && crate::m3_in_m2::check_m3_net_plugins(
                    &net.lobby.description.plugins.0,
                    self.m3_in_m2_enabled,
                    self.m3_in_m2_catalog.as_ref(),
                )
                .is_err()
            {
                self.set_lobby_view(LobbyView::Lobby);
                self.check_lobby_plugins();
            } else {
                let installed = self.effective_installed_plugins();
                let Some(net) = self.net_game() else { return };
                let missing = missing_plugins(&net.lobby.description, &installed);
                if missing.is_empty() {
                    self.set_lobby_view(LobbyView::Lobby);
                    self.check_lobby_plugins();
                } else {
                    self.missing_or_download(missing);
                }
            }
        } else {
            self.check_lobby_plugins();
        }
    }

    fn handle_lobby_update_event(&mut self, event: NetEvent) {
        match event {
            NetEvent::Owner if self.net_game().is_some() => {
                if let State::Net(NetState::Active(net, view)) = &mut self.state {
                    tracing::info!("session: we own this game on our server");
                    net.lobby.owner = true;
                    net.lobby.refresh();
                    if let LobbyView::Postgame(p) = view
                        && !net.disconnected
                    {
                        p.can_restart = may_change_options(&net.lobby);
                    }
                } else if let Some(net) = &mut self.net {
                    tracing::info!("session: we own this game on our server");
                    net.lobby.owner = true;
                    net.lobby.refresh();
                }
            }
            NetEvent::LocalNotice(line) if self.net_game().is_some() => {
                self.chat_reply(&line.0);
            }
            NetEvent::Chat { name, text, kind } if self.net_game().is_some() => {
                if let State::Net(NetState::Active(
                    net,
                    LobbyView::Lobby
                    | LobbyView::MissingPlugins(_)
                    | LobbyView::Downloading(_)
                    | LobbyView::GameOptions(_)
                    | LobbyView::Postgame(_),
                )) = &mut self.state
                {
                    net.lobby.chat.push(ChatLine { kind, name, text });
                } else {
                    tracing::debug!("session: chat out of the lobby");
                }
            }
            NetEvent::Standings(report) => {
                if let State::Net(NetState::Active(net, LobbyView::Postgame(p))) = &mut self.state
                    && net.disconnected
                {
                    p.report = *report;
                } else {
                    tracing::debug!(
                        event = ?NetEvent::Standings(report),
                        screen = self.state.name(),
                        "session: ignored"
                    );
                }
            }
            NetEvent::BarrierWaiting(id) if self.net_game().is_some() => {
                if let Some(net) = self.net_game_mut() {
                    net.barrier_waiting = id.and_then(|id| {
                        net.lobby.player(id).map(|p| {
                            Text(mandrake_net::player_data::until_nul(&p.appearance.name).to_vec())
                        })
                    });
                }
            }
            NetEvent::VeteransSaved { name, saved } => {
                self.chat_reply(&crate::chat_commands::save_line(&name.0, saved));
            }
            NetEvent::VeteransLoaded { name, table } => self.veterans_loaded(&name, table),
            NetEvent::Latencies(_) if self.net_game().is_some_and(|n| n.disconnected) => {}
            NetEvent::Latencies(latencies) if self.net_game().is_some() => {
                if let Some(net) = self.net_game_mut() {
                    net.latencies = latencies;
                }
            }
            NetEvent::Player(player) if self.net_game().is_some() => {
                if let Some(net) = self.net_game_mut() {
                    net.lobby.set_player(*player);
                }
                self.sync_metaserver_hosted_game();
            }
            NetEvent::PlayerLeft { id } if self.net_game().is_some() => {
                if matches!(self.state, State::Playing(_)) {
                    tracing::info!(id, "session: a player left the game");
                }
                if let Some(net) = self.net_game_mut() {
                    net.lobby.remove_player(id);
                }
                self.sync_metaserver_hosted_game();
            }
            event => {
                tracing::debug!(?event, screen = self.state.name(), "session: ignored");
            }
        }
    }
}
