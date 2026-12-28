use super::{NETWORK_SAVE_NAME, NetState, back_log_notices};
use crate::action::Request;
use crate::metaserver::MetaserverSession;
use crate::net::{
    CODE_MIDGAME, CODE_START, ChatLine, FORCED_RESTART, GAME_STARTED, GameKind, JoinFailed,
    JoinFailure, NetEvent, NetNotice, NetRequest, may_change_options, missing_plugins,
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
        match &self.state {
            State::Playing(_) => {
                if let Some(net) = &mut self.net {
                    net.host_lost = true;
                }
            }
            State::Net(NetState::EndBarrier) => {
                if let Some(net) = &mut self.net {
                    net.host_lost = true;
                }
                self.end_barrier_done();
            }
            State::Net(NetState::Postgame(_)) => {
                tracing::info!("session: the host left endi: the main menu");
                self.host_lost_in_endi();
            }
            State::Net(NetState::Lobby | NetState::GameOptions(_)) => {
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
                if matches!(state, State::Net(NetState::Downloading(_))) {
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
        if matches!(event, NetEvent::HostLost) && self.net.is_some() {
            self.host_lost_net_event();
            return;
        }
        match (&mut self.state, event) {
            (_, NetEvent::Available(networking)) => {
                self.main_menu.multiplayer = true;
                self.networking = Some(networking);
                self.recompute_metaserver_compatibility();
            }
            (State::Net(NetState::HostOrJoin(h)), NetEvent::Listening) if h.hosting => {
                self.state = State::Net(NetState::Lobby);
                if let (Some(ms), Some(net)) = (&mut self.metaserver, &self.net) {
                    ms.on_host_listening(&net.lobby.description, net.lobby.metaserver_locked());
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

            (_, NetEvent::DownloadsFrom(url)) if self.net.is_some() => {
                if let Some(net) = &mut self.net {
                    net.download_url = Some(url);
                }
                if let State::Net(NetState::MissingPlugins(missing)) = &self.state {
                    let missing = missing.clone();
                    self.missing_or_download(missing);
                }
            }
            (State::Net(NetState::Downloading(d)), NetEvent::DownloadProgress(progress)) => {
                d.progress = progress;
            }
            (State::Net(NetState::Downloading(_)), NetEvent::DownloadDone(failed)) => {
                if let Some(why) = &failed {
                    tracing::warn!(
                        "session: the download failed: {}",
                        String::from_utf8_lossy(&why.0)
                    );
                }
                let installed = self.effective_installed_plugins();
                let missing = self
                    .net
                    .as_ref()
                    .map(|n| missing_plugins(&n.lobby.description, &installed))
                    .unwrap_or_default();
                if missing.is_empty() {
                    tracing::info!("session: the game's plugins are all here now");
                    self.state = State::Net(NetState::Lobby);
                    self.describe_net_game();
                    self.check_lobby_plugins();
                } else if self.game_kind == GameKind::Myth2
                    && let Some(net) = &self.net
                    && let Err(refusal) = crate::m3_in_m2::check_m3_net_plugins(
                        &net.lobby.description.plugins.0,
                        self.m3_in_m2_enabled,
                        self.m3_in_m2_catalog.as_ref(),
                    )
                {
                    self.state = State::Net(NetState::LobbyFailed(JoinFailed {
                        reason: JoinFailure::InvalidGame,
                        text: refusal.join_notice(),
                    }));
                } else {
                    self.missing_or_download(missing);
                }
            }
            (state, NetEvent::Owner) if self.net.is_some() => {
                if let Some(net) = &mut self.net {
                    tracing::info!("session: we own this game on our server");
                    net.lobby.owner = true;
                    net.lobby.refresh();
                    if let State::Net(NetState::Postgame(p)) = state
                        && !net.disconnected
                    {
                        p.can_restart = may_change_options(&net.lobby);
                    }
                }
            }
            (State::Net(NetState::Lobby), NetEvent::Midgame(start))
                if self.net.as_ref().is_some_and(|n| !n.lobby.host) =>
            {
                tracing::info!("session: state {CODE_MIDGAME:#x}: the game is in play; joining it");
                self.start_net_load_from(Some(start));
            }

            (State::Net(NetState::Lobby), NetEvent::Configuration(CODE_START)) => {
                self.start_net_load();
            }
            (State::Net(NetState::Postgame(_)), NetEvent::Configuration(CODE_START)) => {
                self.state = State::Net(NetState::Lobby);
                self.take_next_map();
                if let (Some(ms), Some(net)) = (&mut self.metaserver, &self.net) {
                    ms.on_return_to_lobby_after_game(
                        &net.lobby.description,
                        net.lobby.metaserver_locked(),
                    );
                }
            }
            (State::Playing(_) | State::Net(NetState::EndBarrier), NetEvent::NextMap(mesh))
                if self.net.as_ref().is_some_and(|n| {
                    matches!(
                        GameKind::of(&n.lobby.description),
                        GameKind::Tfl | GameKind::Myth3
                    )
                }) =>
            {
                if let Some(net) = &mut self.net {
                    net.next_map = Some(mesh);
                }
            }

            (_, NetEvent::LocalNotice(line)) if self.net.is_some() => {
                self.chat_reply(&line.0);
            }
            (state, NetEvent::Chat { name, text, kind }) if self.net.is_some() => match state {
                State::Net(
                    NetState::Lobby
                    | NetState::MissingPlugins(_)
                    | NetState::Downloading(_)
                    | NetState::GameOptions(_)
                    | NetState::Postgame(_),
                ) => {
                    if let Some(net) = &mut self.net {
                        net.lobby.chat.push(ChatLine { kind, name, text });
                    }
                }
                _ => tracing::debug!("session: chat out of the lobby"),
            },

            (State::Loading(_), NetEvent::AllSynced)
                if self.net.as_ref().is_some_and(|n| n.loaded) =>
            {
                self.mission_advances = 0;
                if let Some(net) = &mut self.net
                    && back_log_notices(self.game_kind)
                {
                    net.lobby.chat.push(ChatLine::notice(GAME_STARTED));
                }
                self.requests.push(Request::BeginPlay);
                self.state = State::Playing(None);
            }
            (State::Net(NetState::EndBarrier), NetEvent::AllSynced) => self.end_barrier_done(),
            (
                State::Postgame(_) | State::Cutscene(..) | State::CampaignEnd(..),
                NetEvent::ForcedEnd(kind),
            ) if self.net.as_ref().is_some_and(|n| n.forced_end == 0) => {
                if let Some(net) = &mut self.net {
                    tracing::info!(kind, "session: the forced end came in the postgame");
                    net.forced_end = kind;
                    if let Some(line) = crate::net::forced_end_line(kind) {
                        net.lobby.chat.push(ChatLine::notice(line));
                    }
                }
                self.net_epilogue_opened();
            }
            (State::Playing(_), NetEvent::ForcedEnd(kind)) => {
                if let Some(net) = &mut self.net
                    && net.forced_end == 0
                {
                    net.forced_end = kind;
                    if let Some(line) = crate::net::forced_end_line(kind) {
                        net.lobby.chat.push(ChatLine::notice(line));
                    }
                }
            }
            (_, NetEvent::Plugins(plugins)) => {
                tracing::info!(count = plugins.len(), "session: the plugins read again");
                if let Some(networking) = &mut self.networking {
                    networking.plugins = plugins;
                }
                let installed = self.effective_installed_plugins();
                if let (State::Net(NetState::MissingPlugins(missing)), Some(net)) =
                    (&mut self.state, &self.net)
                {
                    *missing = missing_plugins(&net.lobby.description, &installed);
                }
                self.recompute_metaserver_compatibility();
            }
            (_, NetEvent::SaveAllowed(allowed)) => {
                if let Some(net) = &mut self.net {
                    net.save_allowed = allowed;
                }
            }
            (State::Playing(_), NetEvent::SaveRestoring { ticks, end }) => {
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
            (_, NetEvent::SaveRestored) => {
                if let Some(net) = &mut self.net {
                    net.restoring = None;
                }
            }
            (State::Playing(_), NetEvent::GameOver) => {
                if let Some(net) = &mut self.net {
                    net.game_over = true;
                }
            }
            (
                State::Playing(_) | State::Net(NetState::EndBarrier),
                NetEvent::Configuration(CODE_START),
            ) if self
                .net
                .as_ref()
                .is_some_and(|n| n.forced_end == FORCED_RESTART && !n.lobby.host) =>
            {
                if let Some(net) = &mut self.net {
                    net.start_heard = true;
                }
            }
            (State::Playing(overlay @ None), NetEvent::UnitTrading(trading)) => {
                *overlay = Some(OpenOverlay::UnitTrading(*trading));
            }
            (
                State::Playing(overlay @ Some(OpenOverlay::UnitTrading(_))),
                NetEvent::TradingOver,
            ) => {
                if let Some(OpenOverlay::UnitTrading(trading)) = overlay.take() {
                    self.net_push(NetRequest::TradeUnits(trading.counts));
                }
            }
            (State::Playing(_), NetEvent::AllSynced) => {
                if let Some(net) = &mut self.net {
                    net.end_synced = true;
                }
            }

            (State::Net(NetState::Postgame(p)), NetEvent::Standings(report))
                if self.net.as_ref().is_some_and(|n| n.disconnected) =>
            {
                p.report = *report;
            }
            (_, NetEvent::BarrierWaiting(id)) if self.net.is_some() => {
                if let Some(net) = &mut self.net {
                    net.barrier_waiting = id.and_then(|id| {
                        net.lobby.player(id).map(|p| {
                            Text(mandrake_net::player_data::until_nul(&p.appearance.name).to_vec())
                        })
                    });
                }
            }

            (_, NetEvent::Description(description)) if self.net.is_some() => {
                let is_joiner = self.net.as_ref().is_some_and(|n| !n.lobby.host);
                if self.game_kind == GameKind::Tfl && is_joiner {
                    let host_archive = mandrake_net::tfl::archive_checksum(&description);
                    if host_archive != self.tfl_data[0] {
                        self.state = State::Net(NetState::LobbyFailed(JoinFailed {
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
                        self.state = State::Net(NetState::LobbyFailed(JoinFailed {
                            reason: JoinFailure::InvalidGame,
                            text: tfl_data_text(mandrake_net::tfl::DataMismatch::Plugin {
                                host: description.field_230,
                                ours: self.tfl_data[1],
                            }),
                        }));
                        return;
                    }
                } else if self.game_kind == GameKind::Tfl
                    && description.field_230 != self.tfl_data[1]
                {
                    let _ = self.switch_tfl_plugin(description.field_230);
                }
                let mut host_desc_changed = false;
                if let Some(net) = &mut self.net {
                    let prev = net.lobby.description.clone();
                    net.lobby.description = *description;
                    net.lobby.refresh();
                    host_desc_changed = net.lobby.host && net.lobby.description != prev;
                }
                self.describe_net_game();
                if host_desc_changed {
                    self.sync_metaserver_hosted_game();
                }
                if matches!(self.state, State::Net(NetState::MissingPlugins(_)))
                    && let Some(net) = &self.net
                {
                    if self.game_kind == GameKind::Myth2
                        && crate::m3_in_m2::check_m3_net_plugins(
                            &net.lobby.description.plugins.0,
                            self.m3_in_m2_enabled,
                            self.m3_in_m2_catalog.as_ref(),
                        )
                        .is_err()
                    {
                        self.state = State::Net(NetState::Lobby);
                        self.check_lobby_plugins();
                    } else {
                        let installed = self.effective_installed_plugins();
                        let Some(net) = &self.net else { return };
                        let missing = missing_plugins(&net.lobby.description, &installed);
                        if missing.is_empty() {
                            self.state = State::Net(NetState::Lobby);
                            self.check_lobby_plugins();
                        } else {
                            self.missing_or_download(missing);
                        }
                    }
                } else {
                    self.check_lobby_plugins();
                }
            }
            (State::Net(NetState::GameOptions(o)), NetEvent::GameDescribed(game)) => {
                o.details = Some(crate::screen::FilmDetails {
                    name: Text(o.description.game_name.clone()),
                    game: *game,
                });
            }
            (_, NetEvent::GameDescribed(game)) if self.net.is_some() => {
                if let Some(net) = &mut self.net {
                    net.lobby.details = Some(crate::screen::FilmDetails {
                        name: Text(net.lobby.description.game_name.clone()),
                        game: *game,
                    });
                }
            }
            (_, NetEvent::VeteransSaved { name, saved }) => {
                self.chat_reply(&crate::chat_commands::save_line(&name.0, saved));
            }
            (_, NetEvent::VeteransLoaded { name, table }) => self.veterans_loaded(&name, table),
            (_, NetEvent::Latencies(_)) if self.net.as_ref().is_some_and(|n| n.disconnected) => {}
            (_, NetEvent::Latencies(latencies)) if self.net.is_some() => {
                if let Some(net) = &mut self.net {
                    net.latencies = latencies;
                }
            }
            (_, NetEvent::Player(player)) if self.net.is_some() => {
                if let Some(net) = &mut self.net {
                    net.lobby.set_player(*player);
                }
                self.sync_metaserver_hosted_game();
            }
            (state, NetEvent::PlayerLeft { id }) if self.net.is_some() => {
                if matches!(state, State::Playing(_)) {
                    tracing::info!(id, "session: a player left the game");
                }
                if let Some(net) = &mut self.net {
                    net.lobby.remove_player(id);
                }
                self.sync_metaserver_hosted_game();
            }

            (state, event) => {
                tracing::debug!(?event, screen = state.name(), "session: ignored");
            }
        }
    }
}
