use mandrake_net::game_kind::GameKind;
use mandrake_net::metaserver::client::{LoginConfig, RoomMoveRequest, RoomTarget};
use mandrake_net::metaserver::declaration::{ClientDeclaration, ClientKind, FEATURE_ROOM_MOVE};
use mandrake_net::metaserver::wire::{
    CHAT_FLAG_WHISPER, ChatPacket, MetaserverPlayerData, SCORE_DATUM_COUNT, message_code,
};
use mandrake_net::player_data::{Appearance, until_nul};

use super::MetaserverSession;
use super::compat::find_startup_join_game;
use super::config::{
    BUDDY_ORDER_REFRESH_INTERVAL_MS, DEFAULT_SERVER_LABEL, ROOM_FLAG_LOCKED, ROOM_TYPE_RANKED,
    ROOM_TYPE_TOURNAMENT, STARTUP_JOIN_WAIT_MS,
};
use super::protocol::{
    MetaserverAction, MetaserverCompatContext, MetaserverRequest, MetaserverSessionEvent,
    MetaserverUi, SessionBridge,
};
use super::types::{
    ConnectStage, ErrorReturn, FindPlayerModal, MetaserverConnecting, MetaserverError,
    MetaserverRoom, MetaserverStartupAction, MetaserverStartupTarget, PlayerInfoModal,
    RoomChatKind, RoomChatLine, RoomTab, ServerPluginEntry, ServerSelect,
};
use crate::chat_commands::{VERSION_LINE, format_userid_line};
use crate::text::Text;

pub(super) struct ConnectParams<'a> {
    pub game_kind: GameKind,
    pub login: Text,
    pub password: Text,
    pub guest: bool,
    pub save_password: bool,
    pub update_appearance: bool,
    pub appearance: &'a Appearance,
    pub persist_settings: bool,
}

impl MetaserverSession {
    pub(crate) fn handle_action(
        &mut self,
        action: MetaserverAction,
        game_kind: GameKind,
        appearance: &Appearance,
        on_net_player: bool,
    ) -> SessionBridge {
        match action {
            MetaserverAction::OpenServerSelect
            | MetaserverAction::SelectServer(_)
            | MetaserverAction::ConfirmServerSelect
            | MetaserverAction::SetHostOverride(_)
            | MetaserverAction::UpdateLogin { .. }
            | MetaserverAction::Connect { .. }
            | MetaserverAction::ConnectTransient { .. } => {
                self.handle_login_and_server_action(action, game_kind, appearance, on_net_player)
            }
            MetaserverAction::Cancel => self.handle_cancel(),
            MetaserverAction::DismissError => self.handle_dismiss_error(),
            MetaserverAction::Disconnect => self.handle_disconnect(),
            MetaserverAction::SwitchRoom(_)
            | MetaserverAction::SelectPlayer(_)
            | MetaserverAction::SelectGame(_)
            | MetaserverAction::SelectTab(_)
            | MetaserverAction::RefreshTab { .. }
            | MetaserverAction::Tick { .. }
            | MetaserverAction::SendChat(_)
            | MetaserverAction::SendWhisper { .. }
            | MetaserverAction::ToggleGag(_)
            | MetaserverAction::AddBuddy(_)
            | MetaserverAction::RemoveBuddy(_)
            | MetaserverAction::HostGame { .. }
            | MetaserverAction::JoinSelectedGame
            | MetaserverAction::JoinGame(_) => {
                self.handle_room_action(action, game_kind, appearance)
            }
            MetaserverAction::SubmitGamePassword(_)
            | MetaserverAction::OpenFindPlayer
            | MetaserverAction::SearchPlayers(_)
            | MetaserverAction::SelectSearchResult(_)
            | MetaserverAction::GoToPlayer { .. }
            | MetaserverAction::OpenPlayerInfo(_)
            | MetaserverAction::ToggleOrderScores
            | MetaserverAction::SelectScoreCategory(_)
            | MetaserverAction::EditProfile { .. }
            | MetaserverAction::SaveProfile
            | MetaserverAction::ConfirmUrl
            | MetaserverAction::DeclineUrl
            | MetaserverAction::DismissMissingPlugins
            | MetaserverAction::DownloadMissingPlugins
            | MetaserverAction::ReloadMissingPlugins
            | MetaserverAction::OpenMissingPluginUrl(_) => {
                self.handle_modal_action(action, game_kind)
            }
        }
    }

    fn handle_login_and_server_action(
        &mut self,
        action: MetaserverAction,
        game_kind: GameKind,
        appearance: &Appearance,
        on_net_player: bool,
    ) -> SessionBridge {
        match action {
            MetaserverAction::OpenServerSelect if on_net_player => {
                self.open_server_select();
                SessionBridge::None
            }
            MetaserverAction::SelectServer(index) => {
                if let MetaserverUi::ServerSelect(select) = &mut self.ui
                    && index < select.entries.len()
                {
                    select.selected = index;
                }
                SessionBridge::None
            }
            MetaserverAction::ConfirmServerSelect => {
                if let MetaserverUi::ServerSelect(select) = &self.ui
                    && let Some(entry) = select.entries.get(select.selected)
                {
                    let chosen = entry.plugin.clone();
                    self.config.active_plugin = chosen.clone();
                    self.config.settings.plugin = chosen
                        .clone()
                        .unwrap_or_else(|| DEFAULT_SERVER_LABEL.to_string());
                    self.requests.push(MetaserverRequest::SwitchPlugin(chosen));
                    self.requests.push(MetaserverRequest::SaveSettings(
                        self.config.settings.clone(),
                    ));
                    self.ui = MetaserverUi::Hidden;
                    return SessionBridge::ReturnToNetPlayer;
                }
                SessionBridge::None
            }
            MetaserverAction::SetHostOverride(host) => {
                let normalized = host
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if self.config.settings.host_override != normalized {
                    self.config.settings.host_override = normalized;
                    self.requests.push(MetaserverRequest::SaveSettings(
                        self.config.settings.clone(),
                    ));
                }
                SessionBridge::None
            }
            MetaserverAction::UpdateLogin {
                login,
                password,
                save_password,
                update_appearance,
            } => {
                self.config.settings.login = login;
                self.config.settings.save_password = save_password;
                self.config.settings.update_appearance = update_appearance;
                if save_password {
                    if let Some(pw) = password {
                        self.config.settings.set_password_plaintext(&pw.0);
                    }
                } else {
                    self.config.settings.clear_password();
                }
                self.requests.push(MetaserverRequest::SaveSettings(
                    self.config.settings.clone(),
                ));
                SessionBridge::None
            }
            MetaserverAction::Connect {
                login,
                password,
                guest,
                save_password,
                update_appearance,
            } if on_net_player => {
                self.begin_connect(ConnectParams {
                    game_kind,
                    login,
                    password,
                    guest,
                    save_password,
                    update_appearance,
                    appearance,
                    persist_settings: true,
                });
                SessionBridge::None
            }
            MetaserverAction::ConnectTransient {
                login,
                password,
                guest,
                update_appearance,
            } if on_net_player => {
                self.begin_connect(ConnectParams {
                    game_kind,
                    login,
                    password,
                    guest,
                    save_password: false,
                    update_appearance,
                    appearance,
                    persist_settings: false,
                });
                SessionBridge::None
            }
            _ => SessionBridge::None,
        }
    }

    fn handle_room_action(
        &mut self,
        action: MetaserverAction,
        game_kind: GameKind,
        appearance: &Appearance,
    ) -> SessionBridge {
        match action {
            MetaserverAction::SwitchRoom(room_id) => {
                if matches!(self.ui, MetaserverUi::Room) {
                    self.clear_startup_target();
                    self.switch_room(room_id);
                }
                SessionBridge::None
            }
            MetaserverAction::SelectPlayer(player_id) => {
                if matches!(self.ui, MetaserverUi::Room) {
                    self.room.selected_player =
                        player_id.filter(|id| self.room.player(*id).is_some());
                }
                SessionBridge::None
            }
            MetaserverAction::SelectGame(game_id) => {
                if matches!(self.ui, MetaserverUi::Room) {
                    self.room.selected_game = game_id.filter(|id| self.room.game(*id).is_some());
                }
                SessionBridge::None
            }
            MetaserverAction::SelectTab(tab) => {
                if matches!(self.ui, MetaserverUi::Room) {
                    self.select_tab(tab);
                }
                SessionBridge::None
            }
            MetaserverAction::RefreshTab { now_ms } => {
                self.maybe_refresh_tab(now_ms);
                SessionBridge::None
            }
            MetaserverAction::Tick { now_ms } => {
                self.maybe_check_startup_join_timeout(now_ms);
                self.maybe_refresh_tab(now_ms);
                SessionBridge::None
            }
            MetaserverAction::SendChat(text) => {
                if matches!(self.ui, MetaserverUi::Room) && self.room.pending_room_id.is_none() {
                    self.send_room_chat(text, appearance);
                }
                SessionBridge::None
            }
            MetaserverAction::SendWhisper { target_id, text } => {
                if matches!(self.ui, MetaserverUi::Room) && self.room.pending_room_id.is_none() {
                    self.send_whisper(target_id, text, appearance);
                }
                SessionBridge::None
            }
            MetaserverAction::ToggleGag(player_id) => {
                if matches!(self.ui, MetaserverUi::Room) && player_id != self.room.user_id {
                    if !self.room.gagged_players.remove(&player_id) {
                        self.room.gagged_players.insert(player_id);
                    }
                    self.room.refresh_player_flags();
                    self.room.buddies_rev = self.room.buddies_rev.wrapping_add(1);
                    self.room.order_rev = self.room.order_rev.wrapping_add(1);
                }
                SessionBridge::None
            }
            MetaserverAction::AddBuddy(player_id) => {
                if matches!(self.ui, MetaserverUi::Room)
                    && player_id != 0
                    && player_id != self.room.user_id
                {
                    self.requests.push(MetaserverRequest::UpdateBuddy {
                        player_id,
                        add: true,
                    });
                }
                SessionBridge::None
            }
            MetaserverAction::RemoveBuddy(player_id) => {
                if matches!(self.ui, MetaserverUi::Room) && player_id != 0 {
                    self.requests.push(MetaserverRequest::UpdateBuddy {
                        player_id,
                        add: false,
                    });
                }
                SessionBridge::None
            }
            MetaserverAction::HostGame {
                name,
                password,
                port,
                autohost,
            } => {
                if matches!(self.ui, MetaserverUi::Room)
                    && self.room.pending_room_id.is_none()
                    && let Some(room_id) = self.room.active_room_id
                {
                    self.clear_startup_target();
                    return self.begin_host(game_kind, name, password, port, room_id, autohost);
                }
                SessionBridge::None
            }
            MetaserverAction::JoinSelectedGame => {
                if matches!(self.ui, MetaserverUi::Room)
                    && let Some(game_id) = self.room.selected_game
                {
                    self.clear_startup_target();
                    return self.attempt_join_game(game_kind, game_id);
                }
                SessionBridge::None
            }
            MetaserverAction::JoinGame(game_id) => {
                if matches!(self.ui, MetaserverUi::Room) {
                    self.clear_startup_target();
                    self.room.selected_game = Some(game_id);
                    return self.attempt_join_game(game_kind, game_id);
                }
                SessionBridge::None
            }
            _ => SessionBridge::None,
        }
    }

    fn handle_modal_action(
        &mut self,
        action: MetaserverAction,
        game_kind: GameKind,
    ) -> SessionBridge {
        match action {
            MetaserverAction::SubmitGamePassword(password) => {
                let prompt = match &self.ui {
                    MetaserverUi::PasswordPrompt(p) => p.clone(),
                    _ => return SessionBridge::None,
                };
                self.ui = MetaserverUi::Room;
                self.proceed_join(
                    game_kind,
                    prompt.game_id,
                    prompt.host_address,
                    prompt.port,
                    prompt.target_room_id,
                    password,
                )
            }
            MetaserverAction::OpenFindPlayer => {
                if matches!(self.ui, MetaserverUi::Room) {
                    self.ui = MetaserverUi::FindPlayer(FindPlayerModal::default());
                }
                SessionBridge::None
            }
            MetaserverAction::SearchPlayers(query) => {
                if let MetaserverUi::FindPlayer(modal) = &mut self.ui {
                    modal.query = query.clone();
                    modal.searching = true;
                    modal.results.clear();
                    modal.selected = None;
                    self.requests.push(MetaserverRequest::SearchPlayers(query));
                }
                SessionBridge::None
            }
            MetaserverAction::SelectSearchResult(index) => {
                if let MetaserverUi::FindPlayer(modal) = &mut self.ui {
                    modal.selected = index.filter(|&i| i < modal.results.len());
                }
                SessionBridge::None
            }
            MetaserverAction::GoToPlayer { player_id, room_id } => {
                if matches!(self.ui, MetaserverUi::Room | MetaserverUi::FindPlayer(_)) {
                    self.ui = MetaserverUi::Room;
                    if self.room.active_room_id == Some(room_id) {
                        self.room.active_tab = RoomTab::Players;
                        self.room.selected_player = Some(player_id);
                    } else {
                        self.pending_select_player = Some(player_id);
                        self.switch_room(room_id);
                    }
                }
                SessionBridge::None
            }
            MetaserverAction::OpenPlayerInfo(player_id) => {
                if matches!(self.ui, MetaserverUi::Room) {
                    let is_self = player_id == self.room.user_id && !self.room.is_guest;
                    self.ui = MetaserverUi::PlayerInfo(PlayerInfoModal {
                        player_id,
                        is_self,
                        loading: true,
                        info: None,
                        show_order_scores: false,
                        selected_category: 0,
                        city: Text::default(),
                        state: Text::default(),
                        country: Text::default(),
                        quote: Text::default(),
                        dirty: false,
                    });
                    self.requests
                        .push(MetaserverRequest::QueryPlayerInfo(player_id));
                }
                SessionBridge::None
            }
            MetaserverAction::ToggleOrderScores => {
                if let MetaserverUi::PlayerInfo(modal) = &mut self.ui {
                    modal.show_order_scores = !modal.show_order_scores;
                }
                SessionBridge::None
            }
            MetaserverAction::SelectScoreCategory(cat) => {
                if let MetaserverUi::PlayerInfo(modal) = &mut self.ui {
                    modal.selected_category = cat.min(SCORE_DATUM_COUNT - 1);
                }
                SessionBridge::None
            }
            MetaserverAction::EditProfile {
                city,
                state,
                country,
                quote,
            } => {
                if let MetaserverUi::PlayerInfo(modal) = &mut self.ui
                    && modal.is_self
                {
                    modal.city = city;
                    modal.state = state;
                    modal.country = country;
                    modal.quote = quote;
                    modal.dirty = true;
                }
                SessionBridge::None
            }
            MetaserverAction::SaveProfile => {
                if let MetaserverUi::PlayerInfo(modal) = &mut self.ui
                    && modal.is_self
                {
                    let city = modal.city.clone();
                    let state = modal.state.clone();
                    let country = modal.country.clone();
                    let quote = modal.quote.clone();
                    if let Some(info) = modal.info.as_mut() {
                        info.strings[3] = city.0.clone();
                        info.strings[4] = state.0.clone();
                        info.strings[5] = country.0.clone();
                        info.strings[6] = quote.0.clone();
                    }
                    modal.dirty = false;
                    self.requests.push(MetaserverRequest::UpdatePlayerInfo {
                        city,
                        state,
                        country,
                        quote,
                    });
                }
                SessionBridge::None
            }
            MetaserverAction::ConfirmUrl => {
                if let MetaserverUi::UrlPrompt(modal) = &self.ui {
                    let url = modal.url.clone();
                    self.requests.push(MetaserverRequest::OpenUrl(url));
                    self.ui = if self.room.connected {
                        MetaserverUi::Room
                    } else {
                        MetaserverUi::Hidden
                    };
                }
                SessionBridge::None
            }
            MetaserverAction::DeclineUrl => {
                if matches!(self.ui, MetaserverUi::UrlPrompt(_)) {
                    self.ui = if self.room.connected {
                        MetaserverUi::Room
                    } else {
                        MetaserverUi::Hidden
                    };
                }
                SessionBridge::None
            }
            MetaserverAction::DismissMissingPlugins => {
                if let MetaserverUi::MissingPlugins(modal) = &self.ui {
                    let game_id = modal.game_id;
                    let empty = modal.plugins.is_empty();
                    self.ui = MetaserverUi::Room;
                    if empty {
                        return self.join_game_after_plugin_fetch(game_kind, game_id);
                    }
                }
                SessionBridge::None
            }
            MetaserverAction::DownloadMissingPlugins => {
                if let MetaserverUi::MissingPlugins(modal) = &self.ui
                    && !modal.plugins.is_empty()
                {
                    return SessionBridge::ResolveMissingPlugins {
                        source: crate::plugin_fetch::PluginFetchSource::MetaserverRoom {
                            game_id: modal.game_id,
                        },
                        plugins: modal
                            .plugins
                            .iter()
                            .map(crate::plugin_fetch::MissingPluginSpec::from_net_plugin)
                            .collect(),
                    };
                }
                SessionBridge::None
            }
            MetaserverAction::ReloadMissingPlugins => {
                if matches!(self.ui, MetaserverUi::MissingPlugins(_)) {
                    return SessionBridge::ReloadPlugins;
                }
                SessionBridge::None
            }
            MetaserverAction::OpenMissingPluginUrl(url) => {
                if matches!(self.ui, MetaserverUi::MissingPlugins(_)) && !url.0.is_empty() {
                    self.requests.push(MetaserverRequest::OpenUrl(url));
                }
                SessionBridge::None
            }
            _ => SessionBridge::None,
        }
    }

    pub(crate) fn handle_event(
        &mut self,
        event: MetaserverSessionEvent,
        compat: &MetaserverCompatContext<'_>,
    ) -> SessionBridge {
        match event {
            MetaserverSessionEvent::Wire(wire) => self.handle_wire_event(wire, compat),
            MetaserverSessionEvent::TransportError { message, fatal } => {
                self.pending_join = None;
                self.room.pending_room_id = None;
                self.startup_join_waiting_room = None;
                self.startup_join_wait_started_ms = None;
                self.pending_room_entry_error = None;
                self.preserve_last_room_once = false;
                if self.active_game.is_some() {
                    self.room.connected = false;
                    self.connection_lost_in_game = true;
                    return SessionBridge::NotifyLobbyDisconnected;
                }
                let return_to = if fatal {
                    self.clear_startup_target();
                    self.room.connected = false;
                    ErrorReturn::MainMenu
                } else {
                    self.room.connected = false;
                    ErrorReturn::NetPlayer
                };
                self.requests.push(MetaserverRequest::Disconnect);
                self.ui = MetaserverUi::Error(MetaserverError {
                    message,
                    code: None,
                    return_to,
                });
                SessionBridge::None
            }
            MetaserverSessionEvent::PluginReloaded {
                active_plugin,
                installed_plugins,
                room_names,
            } => {
                self.config.active_plugin = active_plugin;
                self.config.installed_plugins = installed_plugins;
                self.config.room_names = room_names;
                self.refresh_room_names();
                SessionBridge::ReturnToNetPlayer
            }
            MetaserverSessionEvent::GameScoringReport(score) => {
                if self.room.connected && self.active_game_is_host() {
                    self.requests.push(MetaserverRequest::SendGameScore(score));
                }
                SessionBridge::None
            }
            MetaserverSessionEvent::GamePlayerTeamsReady(teams) => {
                if self.room.connected && self.active_game_is_host() {
                    self.requests
                        .push(MetaserverRequest::SendGamePlayerTeams(teams));
                }
                SessionBridge::None
            }
            MetaserverSessionEvent::RecordingHeaderChunk(bytes) => {
                if self.recording_stream_active() {
                    self.requests
                        .push(MetaserverRequest::SendRecordingHeader(bytes));
                }
                SessionBridge::None
            }
            MetaserverSessionEvent::RecordingCommandChunk(bytes) => {
                if self.recording_stream_active() {
                    self.requests
                        .push(MetaserverRequest::SendRecordingCommand(bytes));
                }
                SessionBridge::None
            }
            MetaserverSessionEvent::RecordingEnded { final_tick } => {
                if let Some(ctx) = &mut self.active_game
                    && ctx.is_host
                    && ctx.recording_stream_active
                {
                    self.requests
                        .push(MetaserverRequest::SendRecordingEnd { final_tick });
                    ctx.recording_stream_active = false;
                    self.requests
                        .push(MetaserverRequest::SetRecordingStream(false));
                }
                SessionBridge::None
            }
        }
    }

    pub(super) fn open_server_select(&mut self) {
        let mut entries: Vec<ServerPluginEntry> = self
            .config
            .installed_plugins
            .iter()
            .map(|p| ServerPluginEntry {
                label: p.name.clone(),
                plugin: Some(p.name.clone()),
            })
            .collect();
        entries.push(ServerPluginEntry {
            label: DEFAULT_SERVER_LABEL.to_string(),
            plugin: None,
        });
        let selected = match &self.config.active_plugin {
            Some(active) => entries
                .iter()
                .position(|e| {
                    e.plugin
                        .as_ref()
                        .is_some_and(|p| p.eq_ignore_ascii_case(active))
                })
                .unwrap_or(entries.len() - 1),
            None => entries.len() - 1,
        };
        self.ui = MetaserverUi::ServerSelect(ServerSelect {
            entries,
            selected,
            active_plugin: self.config.active_plugin.clone(),
        });
    }

    pub(super) fn begin_connect(&mut self, params: ConnectParams<'_>) {
        let ConnectParams {
            game_kind,
            login,
            password,
            guest,
            save_password,
            update_appearance,
            appearance,
            persist_settings,
        } = params;
        let effective_guest = guest || login.0.is_empty();
        self.transient_connect = !persist_settings;
        self.preserve_last_room_once = false;
        self.startup_join_waiting_room = None;
        self.startup_join_wait_started_ms = None;
        self.pending_room_entry_error = None;
        if persist_settings {
            self.config.settings.login = if effective_guest {
                Text::default()
            } else {
                login.clone()
            };
            self.config.settings.save_password = save_password;
            self.config.settings.update_appearance = update_appearance;
            if save_password && !effective_guest {
                self.config.settings.set_password_plaintext(&password.0);
            } else {
                self.config.settings.clear_password();
            }
            self.requests.push(MetaserverRequest::SaveSettings(
                self.config.settings.clone(),
            ));
        }

        let (host, port) = self.config.active_endpoint();
        self.login_host = host.clone();
        self.room = MetaserverRoom {
            is_guest: effective_guest,
            auto_fetch_plugins: self.auto_fetch_plugins,
            ..MetaserverRoom::default()
        };
        self.canonical_player = None;
        self.canonical_aux = None;
        self.pending_join = None;
        self.pending_select_player = None;
        self.connection_lost_in_game = false;

        let player_data =
            MetaserverPlayerData::from_appearance_for_kind(appearance, false, game_kind);
        let login_config = LoginConfig {
            login_host: host.clone(),
            login_port: port,
            login: if effective_guest { Vec::new() } else { login.0 },
            password: if effective_guest {
                Vec::new()
            } else {
                password.0
            },
            guest: effective_guest,
            update_appearance,
            player_data,
            language: 0,
            game_kind,
            declaration: Some(ClientDeclaration::new(
                ClientKind::Player,
                FEATURE_ROOM_MOVE,
            )),
        };
        self.ui = MetaserverUi::Connecting(MetaserverConnecting {
            stage: ConnectStage::Login,
            message: Text(b"Connecting to metaserver...".to_vec()),
            host: host.clone(),
            port,
        });
        self.requests.push(MetaserverRequest::ConnectLogin {
            host,
            port,
            config: login_config,
        });
    }

    pub(super) fn handle_cancel(&mut self) -> SessionBridge {
        match &self.ui {
            MetaserverUi::ServerSelect(_) => {
                self.ui = MetaserverUi::Hidden;
                SessionBridge::ReturnToNetPlayer
            }
            MetaserverUi::Connecting(_) => {
                self.pending_join = None;
                self.pending_select_player = None;
                self.clear_startup_target();
                self.transient_connect = false;
                self.preserve_last_room_once = false;
                self.room.connected = false;
                self.requests.push(MetaserverRequest::Disconnect);
                self.ui = MetaserverUi::Hidden;
                SessionBridge::ReturnToMainMenu
            }
            MetaserverUi::Error(_) => self.handle_dismiss_error(),
            MetaserverUi::PasswordPrompt(_)
            | MetaserverUi::FindPlayer(_)
            | MetaserverUi::PlayerInfo(_)
            | MetaserverUi::MissingPlugins(_) => {
                self.ui = MetaserverUi::Room;
                SessionBridge::None
            }
            MetaserverUi::UrlPrompt(_) => {
                self.ui = if self.room.connected {
                    MetaserverUi::Room
                } else {
                    MetaserverUi::Hidden
                };
                SessionBridge::None
            }
            MetaserverUi::Room => self.handle_disconnect(),
            MetaserverUi::Hidden => SessionBridge::None,
        }
    }

    pub(super) fn handle_dismiss_error(&mut self) -> SessionBridge {
        let return_to = match &self.ui {
            MetaserverUi::Error(err) => err.return_to,
            _ => return SessionBridge::None,
        };
        match return_to {
            ErrorReturn::NetPlayer => {
                self.ui = MetaserverUi::Hidden;
                SessionBridge::ReturnToNetPlayer
            }
            ErrorReturn::MainMenu => {
                self.ui = MetaserverUi::Hidden;
                SessionBridge::ReturnToMainMenu
            }
            ErrorReturn::Room => {
                self.ui = if self.room.connected {
                    MetaserverUi::Room
                } else {
                    MetaserverUi::Hidden
                };
                if self.room.connected {
                    SessionBridge::None
                } else {
                    SessionBridge::ReturnToMainMenu
                }
            }
        }
    }

    pub(super) fn handle_disconnect(&mut self) -> SessionBridge {
        self.pending_join = None;
        self.pending_select_player = None;
        self.clear_startup_target();
        self.transient_connect = false;
        self.preserve_last_room_once = false;
        self.active_game = None;
        self.connection_lost_in_game = false;
        self.room.connected = false;
        self.room.active_room_id = None;
        self.room.pending_room_id = None;
        self.room.rooms_rev = self.room.rooms_rev.wrapping_add(1);
        self.room.players.clear();
        self.room.players_rev = self.room.players_rev.wrapping_add(1);
        self.room.games.clear();
        self.room.games_rev = self.room.games_rev.wrapping_add(1);
        self.ui = MetaserverUi::Hidden;
        self.requests.push(MetaserverRequest::Disconnect);
        SessionBridge::ReturnToMainMenu
    }

    pub(super) fn switch_room(&mut self, room_id: i16) {
        if self.room.display_room_id() == Some(room_id) {
            return;
        }
        let Some(entry) = self
            .room
            .rooms
            .iter()
            .find(|r| r.info.room_id == room_id)
            .cloned()
        else {
            self.room.rooms_rev = self.room.rooms_rev.wrapping_add(1);
            self.ui = MetaserverUi::Error(MetaserverError {
                message: Text(b"Requested room does not exist.".to_vec()),
                code: None,
                return_to: ErrorReturn::Room,
            });
            return;
        };
        if entry.is_locked {
            self.pending_join = None;
            self.room.rooms_rev = self.room.rooms_rev.wrapping_add(1);
            self.ui = MetaserverUi::Error(MetaserverError {
                message: Text(b"That room is locked.".to_vec()),
                code: None,
                return_to: ErrorReturn::Room,
            });
            return;
        }
        if entry.is_full {
            self.pending_join = None;
            self.room.rooms_rev = self.room.rooms_rev.wrapping_add(1);
            self.ui = MetaserverUi::Error(MetaserverError {
                message: Text(b"That room is full.".to_vec()),
                code: Some(message_code::ROOM_FULL),
                return_to: ErrorReturn::Room,
            });
            return;
        }
        let target = RoomTarget {
            room_id: entry.info.room_id,
            host: entry.info.resolve_host(&self.login_host),
            port: entry.info.port,
            room_type: entry.info.room_type,
            room_flags: entry.info.room_flags,
        };
        self.enter_other_room(target);
    }

    pub(super) fn sync_room_entry_from_target(&mut self, target: &RoomTarget) {
        if let Some(entry) = self
            .room
            .rooms
            .iter_mut()
            .find(|r| r.info.room_id == target.room_id)
        {
            if let Ok(ipv4) = target.host.parse::<std::net::Ipv4Addr>() {
                entry.info.host_ip = u32::from(ipv4);
            }
            entry.info.port = target.port;
            entry.info.room_type = target.room_type;
            entry.info.room_flags = target.room_flags;
            entry.is_ranked = target.room_type == ROOM_TYPE_RANKED;
            entry.is_tournament = target.room_type == ROOM_TYPE_TOURNAMENT;
            entry.supports_film_stream = entry.info.supports_recording_stream();
            entry.is_locked = target.room_flags & ROOM_FLAG_LOCKED != 0;
        }
    }

    /// Leaves this room for `target`, clearing what this room showed.
    pub(super) fn enter_other_room(&mut self, target: RoomTarget) {
        let room_id = target.room_id;
        self.sync_room_entry_from_target(&target);
        self.pending_room_meta = Some((room_id, target.room_type, target.room_flags));
        self.room.active_room_type = target.room_type;
        self.room.active_room_flags = target.room_flags;
        self.room.pending_room_id = Some(room_id);
        self.room.rooms_rev = self.room.rooms_rev.wrapping_add(1);
        self.room.players.clear();
        self.room.players_rev = self.room.players_rev.wrapping_add(1);
        self.room.games.clear();
        self.room.games_rev = self.room.games_rev.wrapping_add(1);
        self.room.selected_player = None;
        self.room.selected_game = None;
        self.room.motd = None;
        self.room.clear_chat();
        self.ui = MetaserverUi::Room;
        self.requests
            .push(MetaserverRequest::SendChangeRoom(room_id));
        self.requests.push(MetaserverRequest::ConnectRoom(target));
    }

    /// The metaserver asks to move to another room before this one restarts. Out of a game the client goes
    /// at once. In a game (playing, or hosting from this client) it stays, so the game isn't disturbed, and
    /// remembers the room: when the restart drops the connection, reconnecting enters that room.
    pub(super) fn on_room_move(&mut self, request: RoomMoveRequest) {
        let room_id = request.target.room_id;
        let mut notice = b"This room is restarting".to_vec();
        if !request.reason.is_empty() {
            notice.extend_from_slice(b" (");
            notice.extend_from_slice(&request.reason);
            notice.push(b')');
        }
        self.sync_room_entry_from_target(&request.target);
        self.config.settings.last_room = Some(room_id);
        self.requests.push(MetaserverRequest::SaveSettings(
            self.config.settings.clone(),
        ));
        if self.active_game.is_some() {
            notice.extend_from_slice(b"; after the game you'll be in its new room.");
            self.push_room_notice(notice);
            return;
        }
        if !self.room.connected {
            return;
        }
        notice.extend_from_slice(b"; moved you to another room.");
        self.enter_other_room(request.target); // clears the chat, so the notice follows
        self.push_room_notice(notice);
    }

    pub(super) fn push_room_notice(&mut self, text: Vec<u8>) {
        self.room.push_chat(RoomChatLine {
            kind: RoomChatKind::ServerNotice,
            sender_id: None,
            sender_name: Text::default(),
            color: [0; 4],
            text: Text(text),
        });
    }

    pub(super) fn select_tab(&mut self, tab: RoomTab) {
        match tab {
            RoomTab::Players => {
                self.room.active_tab = RoomTab::Players;
            }
            RoomTab::Buddies if self.room.buddies_tab_enabled => {
                self.room.active_tab = RoomTab::Buddies;
                self.requests.push(MetaserverRequest::QueryBuddies);
            }
            RoomTab::Order if self.room.order_tab_enabled => {
                self.room.active_tab = RoomTab::Order;
                self.requests.push(MetaserverRequest::QueryOrder);
            }
            _ => {}
        }
    }

    pub(super) fn maybe_check_startup_join_timeout(&mut self, now_ms: u64) {
        if !self.room.connected
            || !matches!(self.ui, MetaserverUi::Room)
            || self.room.pending_room_id.is_some()
            || self.startup_join_waiting_room.is_none()
            || self.startup_join_waiting_room != self.room.active_room_id
            || !matches!(
                self.startup_target,
                Some(MetaserverStartupTarget {
                    action: MetaserverStartupAction::JoinGame { .. },
                    ..
                })
            )
        {
            return;
        }
        let started = *self.startup_join_wait_started_ms.get_or_insert(now_ms);
        if now_ms.saturating_sub(started) >= STARTUP_JOIN_WAIT_MS {
            self.clear_startup_target();
            self.ui = MetaserverUi::Error(MetaserverError {
                message: Text(b"The requested game is no longer listed in this room.".to_vec()),
                code: None,
                return_to: ErrorReturn::Room,
            });
        }
    }

    pub(super) fn try_fulfill_startup_join(&mut self, game_kind: GameKind) -> SessionBridge {
        if !self.room.connected
            || !matches!(self.ui, MetaserverUi::Room)
            || self.room.pending_room_id.is_some()
            || self.startup_join_waiting_room.is_none()
            || self.startup_join_waiting_room != self.room.active_room_id
        {
            return SessionBridge::None;
        }
        let matched = match &self.startup_target {
            Some(MetaserverStartupTarget {
                action:
                    MetaserverStartupAction::JoinGame {
                        host_user_id,
                        game_name,
                    },
                ..
            }) => find_startup_join_game(
                &self.room.games,
                game_kind,
                *host_user_id,
                game_name.as_ref(),
            ),
            _ => None,
        };
        let Some(game_id) = matched else {
            return SessionBridge::None;
        };
        self.clear_startup_target();
        self.room.selected_game = Some(game_id);
        self.attempt_join_game(game_kind, game_id)
    }

    pub(super) fn maybe_refresh_tab(&mut self, now_ms: u64) {
        if !self.room.connected || !matches!(self.ui, MetaserverUi::Room) {
            return;
        }
        if now_ms.saturating_sub(self.last_tab_refresh_ms) < BUDDY_ORDER_REFRESH_INTERVAL_MS {
            return;
        }
        match self.room.active_tab {
            RoomTab::Buddies if self.room.buddies_tab_enabled => {
                self.last_tab_refresh_ms = now_ms;
                self.requests.push(MetaserverRequest::QueryBuddies);
            }
            RoomTab::Order if self.room.order_tab_enabled => {
                self.last_tab_refresh_ms = now_ms;
                self.requests.push(MetaserverRequest::QueryOrder);
            }
            _ => {}
        }
    }

    pub(super) fn send_room_chat(&mut self, text: Text, appearance: &Appearance) {
        if text.0.is_empty() {
            return;
        }
        if text.0 == b".clear" {
            self.room.clear_chat();
            return;
        }
        if text.0 == b".version" {
            self.room.push_chat(RoomChatLine {
                kind: RoomChatKind::LocalCommand,
                sender_id: None,
                sender_name: Text::default(),
                color: [0; 4],
                text: Text(VERSION_LINE.to_vec()),
            });
            return;
        }
        if text.0 == b".userid" {
            let line = if let Some(selected_id) = self.room.selected_player
                && let Some(player) = self.room.player(selected_id)
            {
                format_userid_line(&player.name.0, player.player_id)
            } else {
                let own_name = self.own_display_name(appearance);
                format_userid_line(&own_name, self.room.user_id)
            };
            self.room.push_chat(RoomChatLine {
                kind: RoomChatKind::LocalCommand,
                sender_id: None,
                sender_name: Text::default(),
                color: [0; 4],
                text: Text(line),
            });
            return;
        }

        let sender_name = self.own_display_name(appearance);
        let color = self.own_primary_color(appearance);
        let chat = ChatPacket::new(color, 0, self.room.user_id, 0, sender_name, text.0);
        self.requests.push(MetaserverRequest::SendRoomChat(chat));
    }

    pub(super) fn send_whisper(&mut self, target_id: u32, text: Text, appearance: &Appearance) {
        if text.0.is_empty() {
            return;
        }
        let sender_name = self.own_display_name(appearance);
        let color = self.own_primary_color(appearance);
        let chat = ChatPacket::new(
            color,
            CHAT_FLAG_WHISPER,
            self.room.user_id,
            target_id,
            sender_name,
            text.0,
        );
        self.requests
            .push(MetaserverRequest::SendWhisper { target_id, chat });
    }

    pub(super) fn own_display_name(&self, appearance: &Appearance) -> Vec<u8> {
        if let Some(canonical) = &self.canonical_player
            && !canonical.name.is_empty()
        {
            return canonical.name.clone();
        }
        until_nul(&appearance.name).to_vec()
    }

    pub(super) fn own_primary_color(&self, appearance: &Appearance) -> [u16; 4] {
        let colors = self
            .canonical_player
            .as_ref()
            .map_or(appearance.colors, |p| p.colors);
        [colors[0], colors[1], colors[2], colors[3]]
    }
}
