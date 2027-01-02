use mandrake_common::FourCC;
use mandrake_common::game_options;

use super::{LobbyView, NetState, name};
use crate::action::{Action, Request};
use crate::catalog::ENTRY_NET_MASK;
use crate::net::{
    ChatTo, FLAG_PASSWORD, GameKind, GameOptions, HostOrJoin, JoinFailure, NETGAME_FILM_PREFIX,
    NetPlayer, NetProtocol, NetRequest, NetSettings, Protocol, film_game, may_change_options,
    may_kick, net_mapsets,
};
use crate::session::{OpenOverlay, Session, State};
use crate::text::Text;

impl Session {
    pub(in crate::session) fn net_settings(&self) -> NetSettings {
        self.networking
            .as_ref()
            .map(|n| n.settings.clone())
            .unwrap_or_default()
    }

    pub(in crate::session) fn net_settings_mut(&mut self) -> &mut NetSettings {
        &mut self
            .networking
            .get_or_insert_with(|| {
                Box::new(crate::net::Networking {
                    settings: NetSettings::default(),
                    plugins: Vec::new(),
                    foundation_checksum: 0,
                    allow_downloads: false,
                    server: None,
                })
            })
            .settings
    }

    pub(in crate::session) fn host_or_join(&self) -> NetState {
        let settings = self.net_settings();
        NetState::HostOrJoin(HostOrJoin {
            address: settings.address,
            port: settings.port,
            lan_broadcast: (!cfg!(target_arch = "wasm32")).then_some(crate::net::LAN_BROADCAST),
            hosting: false,
            host_failed: None,
        })
    }

    pub(in crate::session) fn keep_net_player(&mut self, p: &NetPlayer) {
        self.set_metaserver_startup_target(None);
        let settings = self.net_settings_mut();
        settings.set_name(&p.name);
        settings.set_team(&p.team);
        settings.icon = p.icon;
        settings.colors = p.colors;
        let settings = settings.clone();
        self.requests.push(Request::SaveNetPlayer(settings));
        self.state = State::Net(self.host_or_join());
    }

    pub(in crate::session) fn net_player(&self) -> NetState {
        let settings = self.net_settings();
        NetState::Player(NetPlayer {
            team: settings.team_text(),
            name: settings.name_text(),
            icon: settings.icon,
            colors: settings.colors,
            metaserver: self.metaserver_available(),
        })
    }

    pub(in crate::session) fn leave_net_game(&mut self) {
        self.net = None;
        if matches!(self.state, State::Net(NetState::Active(..))) {
            self.state = State::MainMenu;
        }
        self.game.net = None;
        self.net_load = None;
        if self.game_kind == GameKind::Tfl {
            let target = self
                .tfl
                .as_deref()
                .and_then(|t| t.default_plugin_checksum)
                .unwrap_or(self.tfl_private_checksum);
            if self.tfl_data[1] != target {
                self.switch_tfl_plugin(target);
            }
        }
    }

    pub fn select_tfl_plugin(&mut self, checksum: u32) -> bool {
        if self.game_kind != GameKind::Tfl {
            return false;
        }
        if !self.switch_tfl_plugin(checksum) {
            return false;
        }
        if let Some(tfl) = self.tfl.as_mut() {
            tfl.default_plugin_checksum = (checksum != self.tfl_private_checksum
                && checksum != mandrake_net::tfl::NO_PLUGIN)
                .then_some(checksum);
        }
        true
    }

    pub(in crate::session) fn switch_tfl_plugin(&mut self, checksum: u32) -> bool {
        let known = checksum == self.tfl_private_checksum
            || self
                .tfl_external_plugins
                .iter()
                .any(|p| p.checksum == checksum);
        if !known {
            return false;
        }
        if let Some(tfl) = self.tfl.as_mut() {
            match tfl.switch_plugin(checksum, self.tfl_private_checksum) {
                Ok(changed) => {
                    if changed {
                        let (net_mapset, net_max_teams) = crate::tfl::net_mapset_with_teams(
                            &tfl.archive,
                            b"Myth: The Fallen Lords",
                        );
                        self.catalog.net_mapsets = vec![net_mapset];
                        self.catalog.net_max_teams = net_max_teams;
                        self.catalog.difficulties = tfl
                            .difficulties()
                            .into_iter()
                            .map(|name| crate::screen::Difficulty {
                                name: Text(name),
                                description: Text::default(),
                            })
                            .collect();
                        if matches!(self.state, State::MainMenu) {
                            self.main_menu.intro = tfl.has_intro();
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "session: failed to switch TFL external plugin");
                    return false;
                }
            }
        }
        if self.tfl_data[1] != checksum {
            self.tfl_data[1] = checksum;
            self.net_push(NetRequest::SwitchTflPlugin(checksum));
            self.recompute_metaserver_compatibility();
        }
        true
    }

    pub(in crate::session) fn build_options_mapsets(
        &self,
    ) -> (
        Vec<crate::net::NetMapset>,
        Vec<crate::net::NetMapset>,
        Vec<crate::net::NetMapset>,
    ) {
        let installed = self.effective_installed_plugins();
        let mut mapsets = net_mapsets(
            &self.catalog.net_mapsets,
            &installed,
            ENTRY_NET_MASK,
            &self.catalog.net_max_teams,
        );
        if self.game_kind == GameKind::Tfl {
            let tfl_plugins = self.tfl_plugin_entries();
            if !tfl_plugins.is_empty() {
                if let Some(first) = mapsets.first_mut() {
                    first.plugins = tfl_plugins;
                } else {
                    mapsets.push(crate::net::NetMapset {
                        name: Text(b"Myth: The Fallen Lords".to_vec()),
                        plugin_names: Vec::new(),
                        plugins: tfl_plugins,
                        maps: Vec::new(),
                    });
                }
            }
        }
        let (cooperative_mapsets, cooperative_all_mapsets) =
            match (self.tfl.as_deref(), self.m3.as_deref()) {
                (Some(tfl), _) => (
                    vec![crate::tfl::coop_mapset(&tfl.archive, &tfl.prefs, false)],
                    vec![crate::tfl::coop_mapset(&tfl.archive, &tfl.prefs, true)],
                ),
                (_, Some(m3)) => (vec![m3.coop_mapset()], Vec::new()),
                (None, None) => (
                    net_mapsets(
                        &self.catalog.campaigns,
                        &installed,
                        crate::rules::ENTRY_SOLO,
                        &self.catalog.net_max_teams,
                    ),
                    Vec::new(),
                ),
            };
        (mapsets, cooperative_mapsets, cooperative_all_mapsets)
    }

    pub(in crate::session) fn net_push(&mut self, request: NetRequest) {
        self.requests.push(Request::Net(request));
    }

    pub(in crate::session) fn net_act(&mut self, action: Action) -> Option<Action> {
        if matches!(self.state, State::MainMenu) && action == Action::Multiplayer {
            if let Some(server) = self.direct_server().filter(|_| self.main_menu.multiplayer) {
                self.join_direct(server, Text::default());
            } else if self.main_menu.multiplayer {
                self.state = State::Net(self.net_player());
            } else {
                tracing::debug!("session: no networking here");
            }
            return None;
        }
        if matches!(self.state, State::MainMenu)
            && let Action::JoinByAddress { address, password } = &action
        {
            if let Some(server) = self.direct_server().filter(|s| s == address) {
                self.join_direct(server, password.clone());
            } else if !address.0.is_empty() {
                self.join_by_address(address.clone(), password.clone());
            }
            return None;
        }
        if self.net.is_some()
            && matches!(self.state, State::Playing(Some(OpenOverlay::Paused(_))))
            && action == Action::QuitToMenu
        {
            self.net_push(NetRequest::Leave);
            self.requests.push(Request::DropGame);
            self.leave_net_game();
            if !self.finish_net_game_return() {
                self.state = State::MainMenu;
            }
            return None;
        }
        if let State::Playing(overlay @ Some(OpenOverlay::UnitTrading(_))) = &mut self.state {
            let Some(OpenOverlay::UnitTrading(trading)) = overlay.as_mut() else {
                return Some(action);
            };
            match action {
                Action::SetTradeCounts(counts) => {
                    if counts.len() == trading.counts.len() {
                        trading.counts = counts;
                    }
                }
                Action::Ok => {
                    let counts = std::mem::take(&mut trading.counts);
                    *overlay = None;
                    self.net_push(NetRequest::TradeUnits(counts));
                }
                Action::Cancel => *overlay = None,
                action => return Some(action),
            }
            return None;
        }
        if self.net.is_some() && matches!(self.state, State::Postgame(_)) {
            return self.net_epilogue_act(action);
        }
        let direct = self.networking.as_ref().is_some_and(|n| n.server.is_some());
        let direct_player_ok = matches!(self.game_kind, GameKind::Tfl | GameKind::Myth3);
        let State::Net(state) = &mut self.state else {
            return Some(action);
        };
        match (state, action) {
            (NetState::Player(_) | NetState::Protocol(..), action) => {
                self.net_player_act(action, direct_player_ok);
            }
            (NetState::HostOrJoin(_), action) => self.net_host_or_join_act(action),
            (NetState::Joining(..), Action::Cancel) => {
                self.join_failed(JoinFailure::Cancelled, Text::default());
            }
            (NetState::JoinFailed(_), Action::Ok) if direct => {
                if !self.finish_net_game_return() {
                    self.state = State::MainMenu;
                }
            }
            (NetState::JoinFailed(_), Action::Ok) => {
                if !self.finish_net_game_return() {
                    self.state = State::Net(self.host_or_join());
                }
            }
            (NetState::Active(_, LobbyView::MissingPlugins(missing)), Action::Ok)
                if missing.is_empty() =>
            {
                tracing::info!("session: the game's plugins are all here now");
                self.set_lobby_view(LobbyView::Lobby);
                self.describe_net_game();
                self.check_lobby_plugins();
            }
            (NetState::Active(_, LobbyView::MissingPlugins(_)), Action::ReloadPlugins) => {
                self.net_push(NetRequest::ReloadPlugins);
            }
            (
                NetState::Active(_, LobbyView::MissingPlugins(missing)),
                Action::FindMissingPlugins,
            ) => {
                let missing = missing.clone();
                self.download_missing_lobby_plugins(missing);
            }
            (NetState::Active(_, LobbyView::MissingPlugins(_)), Action::OpenPluginUrl(url)) => {
                if !url.0.is_empty() {
                    self.requests.push(Request::OpenUrl(url));
                }
            }
            (NetState::Active(_, LobbyView::Downloading(_)), Action::Cancel) => {
                tracing::info!("session: the download was cancelled");
                self.net_push(NetRequest::CancelDownload);
                self.net_push(NetRequest::Leave);
                self.leave_net_game();
                if !self.finish_net_game_return() {
                    self.state = State::MainMenu;
                }
            }
            (
                NetState::Active(_, LobbyView::MissingPlugins(_) | LobbyView::LobbyFailed(_)),
                Action::Ok,
            ) => {
                self.net_push(NetRequest::Leave);
                self.leave_net_game();
                if !self.finish_net_game_return() {
                    self.state = State::MainMenu;
                }
            }

            (
                NetState::Active(_, LobbyView::Lobby | LobbyView::GameOptions(_)),
                Action::ChatCommand(command),
            ) => {
                self.chat_command(command);
            }
            (NetState::Active(_, LobbyView::Postgame(p)), Action::ChatCommand(command))
                if p.can_chat =>
            {
                self.chat_command(command);
            }
            (
                NetState::Active(_, LobbyView::Lobby | LobbyView::GameOptions(_)),
                Action::LobbyChat(text),
            ) => {
                self.net_push(NetRequest::Chat(text));
            }
            (NetState::Active(_, LobbyView::Postgame(p)), Action::LobbyChat(text))
                if p.can_chat =>
            {
                self.net_push(NetRequest::Chat(text));
            }
            (NetState::Active(_, LobbyView::Postgame(p)), Action::LobbyChatTo(to, text))
                if p.can_chat =>
            {
                self.send_lobby_chat_to(to, text);
            }
            (
                NetState::Active(_, LobbyView::Lobby | LobbyView::GameOptions(_)),
                Action::LobbyChatTo(to, text),
            ) => {
                self.send_lobby_chat_to(to, text);
            }
            (NetState::Active(_, LobbyView::Lobby), action) => self.lobby_act(action),
            (NetState::Active(_, LobbyView::GameOptions(_)), action) => {
                self.net_game_options_act(action)
            }
            (NetState::Active(_, LobbyView::Postgame(_)), action) => self.net_postgame_act(action),

            (NetState::Notice(_), Action::Ok) => self.state = State::MainMenu,
            (NetState::Active(_, LobbyView::EndBarrier), Action::Cancel) => {
                tracing::info!("session: the end barrier given up");
                self.end_barrier_done();
            }

            (state, action) => {
                tracing::debug!(?action, screen = name(state), "session: ignored");
            }
        }
        None
    }

    pub(in crate::session) fn send_lobby_chat_to(&mut self, to: ChatTo, text: Text) {
        if to == ChatTo::All {
            self.net_push(NetRequest::Chat(text));
        } else {
            self.requests.push(Request::NetChatTo(to, text));
        }
    }

    pub(in crate::session) fn net_player_act(&mut self, action: Action, tfl: bool) {
        let State::Net(state) = &mut self.state else {
            return;
        };
        match (state, action) {
            (
                NetState::Player(p) | NetState::Protocol(_, p),
                Action::SetNetPlayer {
                    name,
                    team,
                    icon,
                    colors,
                },
            ) => {
                p.name = name;
                p.team = team;
                p.icon = icon;
                p.colors = colors;
            }
            (NetState::Player(p), Action::ChooseOther) => {
                let player = p.clone();
                self.state = State::Net(NetState::Protocol(
                    NetProtocol {
                        protocols: vec![Protocol::TcpIp],
                        selected: Protocol::TcpIp,
                    },
                    player,
                ));
            }
            (NetState::Protocol(_, p), Action::ChooseMetaserver) if p.metaserver => {
                let player = p.clone();
                self.state = State::Net(NetState::Player(player));
            }
            (NetState::Player(_), Action::Cancel) => {
                self.set_metaserver_startup_target(None);
                self.state = State::MainMenu;
            }
            (NetState::Player(p), Action::Ok) if tfl => {
                let p = p.clone();
                self.keep_net_player(&p);
            }
            (NetState::Protocol(_, p), Action::Ok) => {
                let p = p.clone();
                self.keep_net_player(&p);
            }
            (NetState::Protocol(..), Action::Cancel) => {
                self.set_metaserver_startup_target(None);
                self.state = State::MainMenu;
            }
            (state, action) => {
                tracing::debug!(?action, screen = name(state), "session: ignored");
            }
        }
    }

    pub(in crate::session) fn net_host_or_join_act(&mut self, action: Action) {
        let State::Net(NetState::HostOrJoin(h)) = &mut self.state else {
            return;
        };
        match action {
            Action::Ok if h.host_failed.is_some() => {
                h.host_failed = None;
            }
            Action::Cancel if h.hosting => {
                h.hosting = false;
                self.net = None;
                self.net_push(NetRequest::Leave);
                self.finish_net_game_return();
            }
            action if h.hosting || h.host_failed.is_some() => {
                tracing::debug!(?action, "session: waiting for the host's game");
            }
            Action::JoinByAddress { address, password } if !address.0.is_empty() => {
                self.join_by_address(address, password);
            }
            Action::JoinLanGame { address, password } => self.join_lan_game(address, password),
            Action::HostGame {
                name,
                password,
                port,
                autohost,
            } => self.host_game(name, password, port, autohost),
            Action::Cancel => self.state = State::Net(self.net_player()),
            action => tracing::debug!(?action, screen = "host or join", "session: ignored"),
        }
    }

    pub(in crate::session) fn net_game_options_act(&mut self, action: Action) {
        let State::Net(NetState::Active(_, LobbyView::GameOptions(o))) = &mut self.state else {
            return;
        };
        if o.picker.is_some() {
            self.net_picker_act(action);
            return;
        }
        match action {
            Action::LoadNetSave
                if o.description.parameters.options & game_options::COOPERATIVE != 0 =>
            {
                o.picker = Some(Box::default());
                self.requests.push(Request::ListSaves);
            }
            Action::ClearNetSave => {
                o.saved_game = None;
                o.description.parameters.flags &= !1;
            }
            Action::SetGameOptions(mut description) => {
                if self.game_kind == GameKind::Myth3 {
                    description.parameters.plugin_count = description.plugins.0.len() as u16;
                }
                if o.description != *description {
                    o.description = *description;
                    let game = film_game(&o.description);
                    self.requests.push(Request::DescribeNetGame(Box::new(game)));
                }
            }
            Action::SelectTflPlugin(checksum) if self.game_kind == GameKind::Tfl => {
                if self.switch_tfl_plugin(checksum) {
                    let (mapsets, cooperative_mapsets, cooperative_all_mapsets) =
                        self.build_options_mapsets();
                    if let State::Net(NetState::Active(_, LobbyView::GameOptions(o))) =
                        &mut self.state
                    {
                        o.mapsets = mapsets;
                        o.cooperative_mapsets = cooperative_mapsets;
                        o.cooperative_all_mapsets = cooperative_all_mapsets;
                        o.description.field_230 = checksum;
                        let solo =
                            o.description.parameters.options & game_options::COOPERATIVE != 0;
                        let maps = if solo {
                            o.cooperative_mapsets
                                .first()
                                .map_or(&[][..], |m| m.maps.as_slice())
                        } else {
                            o.mapsets.first().map_or(&[][..], |m| m.maps.as_slice())
                        };
                        let current = FourCC(o.description.parameters.mesh);
                        let valid_current = maps.iter().any(|m| m.mesh == current)
                            || (solo
                                && o.cooperative_all_mapsets
                                    .first()
                                    .is_some_and(|m| m.maps.iter().any(|map| map.mesh == current)));
                        if !valid_current && let Some(first) = maps.first() {
                            o.description.parameters.mesh = first.mesh.0;
                            o.description.map_name = first.name.0.clone();
                        }
                        let game = film_game(&o.description);
                        self.requests.push(Request::DescribeNetGame(Box::new(game)));
                    }
                }
            }
            Action::SetGamePassword(password) => {
                if self.game_kind == GameKind::Myth3 {
                    if password.0.is_empty() {
                        o.description.flags &= !FLAG_PASSWORD;
                    } else {
                        o.description.flags |= FLAG_PASSWORD;
                    }
                }
                o.password = password;
            }
            Action::Ok => {
                let description = o.description.clone();
                let password = o.password.clone();
                let saved_game = o.saved_game.clone();
                let mut push_save = None;
                let mut push_desc = None;
                if let Some(net) = self.net_game_mut() {
                    let path = saved_game.as_ref().map(|s| s.path.clone());
                    if net.saved_game.is_some() || path.is_some() {
                        push_save = Some(path);
                    }
                    net.saved_game = saved_game;
                    net.password = password.clone();
                    net.lobby.description = description;
                    net.lobby.refresh();
                    push_desc = Some(net.lobby.description.clone());
                }
                if let Some(path) = push_save {
                    self.requests.push(Request::Net(NetRequest::NetSave(path)));
                }
                if let Some(description) = push_desc {
                    self.requests
                        .push(Request::Net(NetRequest::Password(password)));
                    self.net_push(NetRequest::Options(Box::new(description)));
                }
                self.describe_net_game();
                self.sync_metaserver_hosted_game();
                self.set_lobby_view(LobbyView::Lobby);
            }
            Action::Cancel => {
                if self.game_kind == GameKind::Tfl
                    && let Some(lobby_plugin) =
                        self.net_game().map(|n| n.lobby.description.field_230)
                    && self.tfl_data[1] != lobby_plugin
                {
                    self.switch_tfl_plugin(lobby_plugin);
                }
                self.set_lobby_view(LobbyView::Lobby);
            }
            action => tracing::debug!(?action, screen = "game options", "session: ignored"),
        }
    }

    pub(in crate::session) fn net_postgame_act(&mut self, action: Action) {
        let State::Net(NetState::Active(net, LobbyView::Postgame(p))) = &self.state else {
            return;
        };
        let disconnected = net.disconnected;
        let can_restart = p.can_restart;
        match action {
            Action::SaveReplay { name } => {
                let mut film = NETGAME_FILM_PREFIX.to_vec();
                film.extend_from_slice(&name.0);
                self.requests.push(Request::SaveFilm { name: Text(film) });
            }
            Action::RestartNetGame if can_restart => {
                self.net_push(NetRequest::Restart);
            }
            Action::Ok if disconnected => {
                self.leave_net_game();
                if !self.finish_net_game_return() {
                    self.state = State::MainMenu;
                }
            }
            Action::Ok => {
                self.set_lobby_view(LobbyView::Lobby);
                let lobby_meta = self
                    .net_game()
                    .map(|n| (n.lobby.description.clone(), n.lobby.metaserver_locked()));
                if let (Some(ms), Some((description, locked))) = (&mut self.metaserver, lobby_meta)
                {
                    ms.on_return_to_lobby_after_game(&description, locked);
                }
            }
            Action::Leave => {
                self.net_push(NetRequest::Leave);
                self.leave_net_game();
                if !self.finish_net_game_return() {
                    self.state = State::MainMenu;
                }
            }
            action => tracing::debug!(?action, screen = "net postgame", "session: ignored"),
        }
    }

    pub(in crate::session) fn net_picker_act(&mut self, action: Action) {
        let asking = self
            .saved_games_mut()
            .is_some_and(|s| s.delete_save.is_some());
        match action {
            Action::ConfirmDeleteSave if asking => self.delete_save(),
            Action::Cancel if asking => {
                if let Some(s) = self.saved_games_mut() {
                    s.delete_save = None;
                }
            }
            _ if asking => tracing::debug!("session: Delete's question is open"),
            Action::DeleteSave => self.ask_delete_save(),
            Action::ChooseSave(row) => self.choose_save(Some(row)),
            Action::OpenSave => {
                let chosen = self
                    .saved_games_mut()
                    .filter(|s| s.can_open)
                    .and_then(|s| s.selected)
                    .and_then(|row| self.saves.saves.get(row))
                    .cloned();
                let none = self.saved_games_mut().is_some_and(|s| s.selected.is_none());
                if let State::Net(NetState::Active(_, LobbyView::GameOptions(o))) = &mut self.state
                {
                    if let Some(save) = chosen {
                        o.description =
                            crate::net::description_from_save(&o.description, &save.game);
                        o.saved_game = Some(crate::net::NetSavedGame {
                            name: save.name.clone(),
                            snapshot: save.snapshot.clone(),
                            path: save.path.clone(),
                        });
                        o.picker = None;
                        let game = film_game(&o.description);
                        self.requests.push(Request::DescribeNetGame(Box::new(game)));
                    } else if none {
                        o.picker = None;
                    }
                }
            }
            Action::Cancel => {
                if let State::Net(NetState::Active(_, LobbyView::GameOptions(o))) = &mut self.state
                {
                    o.picker = None;
                }
            }
            action => tracing::debug!(?action, "session: Continue Saved Game is open over !ngp"),
        }
    }

    pub(in crate::session) fn describe_net_game(&mut self) {
        if let Some(net) = self.net_game() {
            let game = film_game(&net.lobby.description);
            self.requests.push(Request::DescribeNetGame(Box::new(game)));
        }
    }

    pub(in crate::session) fn lobby_act(&mut self, action: Action) {
        let Some(net) = self.net_game_mut() else {
            return;
        };
        let lobby = &mut net.lobby;
        match action {
            Action::SetReady(ready) => {
                let id = lobby.local_id;
                if let Some(mut me) = lobby.player(id).cloned() {
                    me.ready = u32::from(ready);
                    lobby.set_player(me);
                }
                self.net_push(NetRequest::Ready(ready));
            }
            Action::OpenOptions if may_change_options(lobby) => {
                let description = lobby.description.clone();
                let password = net.password.clone();
                let details = lobby.details.clone();
                let saved_game = net.saved_game.clone();
                let (mapsets, cooperative_mapsets, cooperative_all_mapsets) =
                    self.build_options_mapsets();
                let options = GameOptions {
                    description,
                    password,
                    mapsets,
                    cooperative_mapsets,
                    cooperative_all_mapsets,
                    difficulties: self.catalog.difficulties.clone(),
                    details,
                    saved_game,
                    picker: None,
                };
                self.set_lobby_view(LobbyView::GameOptions(Box::new(options)));
            }
            Action::StartNetGame if lobby.can_start => self.start_net_game(),
            Action::Kick(id) if may_kick(lobby, id) => {
                let kicked_is_bot = lobby
                    .player(id)
                    .is_some_and(mandrake_net::ours::is_bot_record);
                if lobby.host && !kicked_is_bot {
                    let lowered = mandrake_net::lobby::boot_unready(
                        &lobby.net_players(),
                        lobby.local_id as u16,
                        id,
                    );
                    for p in lobby.players.iter_mut() {
                        if !mandrake_net::ours::is_bot_record(p)
                            && lowered.iter().any(|&l| i32::from(l) == p.net_id)
                        {
                            p.ready = 0;
                        }
                    }
                }
                lobby.remove_player(id);
                self.net_push(NetRequest::Kick(id));
                self.sync_metaserver_hosted_game();
            }
            Action::TeamButton(chosen) => self.net_push(NetRequest::TeamButton(chosen)),
            Action::TeamKick(id) => {
                if let Ok(id) = u16::try_from(id) {
                    self.net_push(NetRequest::TeamKick(id));
                }
            }
            Action::TeamLock => self.net_push(NetRequest::TeamLock),
            Action::Lock(locked) if may_change_options(lobby) => {
                lobby.locked = locked;
                self.net_push(NetRequest::Lock(locked));
                self.sync_metaserver_hosted_game();
            }
            Action::Leave => {
                self.net_push(NetRequest::Leave);
                self.leave_net_game();
                if !self.finish_net_game_return() {
                    self.state = State::MainMenu;
                }
            }
            action => tracing::debug!(?action, "session: not in this lobby"),
        }
    }
}
