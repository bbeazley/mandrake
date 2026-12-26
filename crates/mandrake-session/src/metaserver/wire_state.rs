use mandrake_net::game_description::{FLAG_PASSWORD, Plugin};
use mandrake_net::game_kind::GameKind;
use mandrake_net::metaserver::client::{MetaserverEvent, RoomTarget};
use mandrake_net::metaserver::wire::{
    CHAT_FLAG_LOCAL_ECHO, GameListEntry, MetaserverPlayerData, PLAYER_FLAG_ADMIN,
    PLAYER_FLAG_GUEST, PlayerListEntry, PlayerSearchEntry, RoomInfo, message_code, verb,
};

use super::MetaserverSession;
use super::compat::{
    check_game_compatibility_with_tfl, default_message_for_code, effective_rank_icon,
    normalized_wire_game_name,
};
use super::config::{
    GAME_FLAG_CLOSED, GAME_FLAG_IN_PROGRESS, GAME_FLAG_MIDGAME_ALLOWED, ROOM_FLAG_LOCKED,
    ROOM_TYPE_RANKED, ROOM_TYPE_TOURNAMENT,
};
use super::protocol::{MetaserverRequest, MetaserverUi, SessionBridge};
use super::types::{
    ConnectStage, ErrorReturn, MetaserverConnecting, MetaserverError, MetaserverStartupAction,
    MetaserverStartupTarget, RoomChatKind, RoomChatLine, RoomEntry, RoomGame, RoomPlayer, RoomTab,
    SearchPlayerResult, UrlPromptModal,
};
use crate::net::{DataChecksums, TflExternalPlugin};
use crate::text::Text;

pub(super) const DISCONNECTED_NOTICE: &[u8] = b"Connection to metaserver lost.";

impl MetaserverSession {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_wire_event(
        &mut self,
        event: MetaserverEvent,
        game_kind: GameKind,
        installed_plugins: &[Plugin],
        foundation_checksum: u32,
        tfl_data: DataChecksums,
        tfl_external_plugins: &[TflExternalPlugin],
        hosted_game_name: Option<&[u8]>,
    ) -> SessionBridge {
        match event {
            MetaserverEvent::LoggedIn { user_id, order_id } => {
                self.room.user_id = user_id;
                self.room.order_id = order_id;
                self.room.order_tab_enabled = order_id != 0 || !self.room.order_members.is_empty();
                if let MetaserverUi::Connecting(conn) = &mut self.ui {
                    conn.stage = ConnectStage::Authenticating;
                    conn.message = Text(b"Loading room list...".to_vec());
                }
            }
            MetaserverEvent::CanonicalPlayerData { aux, data } => {
                self.canonical_aux = Some(aux);
                if aux.order_id != 0 {
                    self.room.order_id = aux.order_id;
                    self.room.order_tab_enabled = true;
                }
                if let Ok(parsed) = MetaserverPlayerData::read(&data) {
                    self.canonical_player = Some(parsed);
                }
            }
            MetaserverEvent::RoomList(rooms) => {
                self.update_rooms(&rooms);
                if matches!(
                    self.ui,
                    MetaserverUi::Connecting(MetaserverConnecting {
                        stage: ConnectStage::Login | ConnectStage::Authenticating,
                        ..
                    })
                ) {
                    if let Some(target) = self.pick_initial_room(&rooms) {
                        self.pending_room_meta =
                            Some((target.room_id, target.room_type, target.room_flags));
                        self.ui = MetaserverUi::Connecting(MetaserverConnecting {
                            stage: ConnectStage::EnteringRoom {
                                room_id: target.room_id,
                            },
                            message: Text(b"Entering room...".to_vec()),
                            host: target.host.clone(),
                            port: target.port,
                        });
                        self.requests.push(MetaserverRequest::ConnectRoom(target));
                    } else {
                        self.requests.push(MetaserverRequest::Disconnect);
                        let err = self.pending_room_entry_error.take().map_or_else(
                            || MetaserverError {
                                message: Text(b"No rooms available on metaserver.".to_vec()),
                                code: None,
                                return_to: ErrorReturn::NetPlayer,
                            },
                            |mut err| {
                                err.return_to = ErrorReturn::NetPlayer;
                                err
                            },
                        );
                        self.ui = MetaserverUi::Error(err);
                    }
                }
            }
            MetaserverEvent::ConnectRoom(target) => {
                self.sync_room_entry_from_target(&target);
                self.pending_room_meta =
                    Some((target.room_id, target.room_type, target.room_flags));
                self.requests.push(MetaserverRequest::ConnectRoom(target));
            }
            MetaserverEvent::MoveRoom(request) => {
                self.on_room_move(request);
            }
            MetaserverEvent::RoomEntered {
                room_id,
                user_id,
                max_players_per_room,
            } => {
                if user_id != 0 {
                    self.room.user_id = user_id;
                }
                self.room.max_players_per_room = max_players_per_room;
                self.room.active_room_id = Some(room_id);
                self.room.pending_room_id = None;
                if let Some((pid, rtype, rflags)) = self.pending_room_meta.take()
                    && pid == room_id
                {
                    self.room.active_room_type = rtype;
                    self.room.active_room_flags = rflags;
                } else if let Some(entry) =
                    self.room.rooms.iter().find(|r| r.info.room_id == room_id)
                {
                    self.room.active_room_type = entry.info.room_type;
                    self.room.active_room_flags = entry.info.room_flags;
                }
                self.room.connected = true;
                let skip_last_room_save =
                    std::mem::take(&mut self.preserve_last_room_once) || self.transient_connect;
                if !skip_last_room_save {
                    self.config.settings.last_room = Some(room_id);
                    self.requests.push(MetaserverRequest::SaveSettings(
                        self.config.settings.clone(),
                    ));
                }
                self.refresh_room_full_flags();
                self.room.rooms_rev = self.room.rooms_rev.wrapping_add(1);
                if let Some(err) = self.pending_room_entry_error.take() {
                    self.ui = MetaserverUi::Error(err);
                    return SessionBridge::None;
                }
                self.ui = MetaserverUi::Room;
                if let Some(pending) = self.pending_join.take()
                    && pending.target_room_id == room_id
                {
                    return self.proceed_join(
                        game_kind,
                        pending.game_id,
                        pending.host_address,
                        pending.port,
                        pending.target_room_id,
                        pending.password,
                    );
                }
                if let Some(target) = self.startup_target.as_ref()
                    && target.room_id.is_none_or(|rid| rid == room_id)
                {
                    match &target.action {
                        MetaserverStartupAction::EnterRoomOnly => {
                            self.clear_startup_target();
                        }
                        MetaserverStartupAction::HostGame { .. } => {
                            let Some(MetaserverStartupTarget {
                                action:
                                    MetaserverStartupAction::HostGame {
                                        name,
                                        password,
                                        port,
                                        autohost,
                                    },
                                ..
                            }) = self.clear_and_take_startup_target()
                            else {
                                unreachable!();
                            };
                            return self
                                .begin_host(game_kind, name, password, port, room_id, autohost);
                        }
                        MetaserverStartupAction::JoinGame { .. } => {
                            self.startup_join_waiting_room = Some(room_id);
                            self.startup_join_wait_started_ms = None;
                            if !self.room.games.is_empty() {
                                return self.try_fulfill_startup_join(game_kind);
                            }
                        }
                    }
                }
            }
            MetaserverEvent::Motd(motd) => {
                let text = Text(motd);
                self.room.motd = Some(text.clone());
                if !text.0.is_empty() {
                    self.room.push_chat(RoomChatLine {
                        kind: RoomChatKind::Motd,
                        sender_id: None,
                        sender_name: Text::default(),
                        color: [0; 4],
                        text,
                    });
                }
            }
            MetaserverEvent::PlayerList(entries) => {
                self.apply_player_list(&entries);
            }
            MetaserverEvent::GameList(entries) => {
                self.apply_game_list(
                    &entries,
                    game_kind,
                    installed_plugins,
                    foundation_checksum,
                    tfl_data,
                    tfl_external_plugins,
                    hosted_game_name,
                );
                return self.try_fulfill_startup_join(game_kind);
            }
            MetaserverEvent::RoomChat(chat) => {
                if !self.room.is_gagged(chat.sender_id) {
                    self.room.push_chat(RoomChatLine {
                        kind: RoomChatKind::Chat,
                        sender_id: Some(chat.sender_id),
                        sender_name: Text(chat.sender_name),
                        color: chat.color,
                        text: Text(chat.message),
                    });
                }
            }
            MetaserverEvent::Whisper {
                sender_id,
                target_id,
                chat,
            } => {
                let is_outgoing = (self.room.user_id != 0 && sender_id == self.room.user_id)
                    || (chat.flags & CHAT_FLAG_LOCAL_ECHO) != 0;
                if is_outgoing {
                    let effective_target = if target_id != 0 {
                        target_id
                    } else {
                        chat.target_id
                    };
                    let target_name = self
                        .room
                        .player(effective_target)
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| Text(format!("Player {effective_target}").into_bytes()));
                    self.room.push_chat(RoomChatLine {
                        kind: RoomChatKind::WhisperTo,
                        sender_id: Some(effective_target),
                        sender_name: target_name,
                        color: chat.color,
                        text: Text(chat.message),
                    });
                } else if !self.room.is_gagged(sender_id) {
                    self.room.push_chat(RoomChatLine {
                        kind: RoomChatKind::WhisperFrom,
                        sender_id: Some(sender_id),
                        sender_name: Text(chat.sender_name),
                        color: chat.color,
                        text: Text(chat.message),
                    });
                }
            }
            MetaserverEvent::ServerMessage { code, text } => {
                return self.handle_server_message(code, text);
            }
            MetaserverEvent::ServerNotice { text, .. } => {
                if !text.is_empty() {
                    self.room.push_chat(RoomChatLine {
                        kind: RoomChatKind::ServerNotice,
                        sender_id: None,
                        sender_name: Text::default(),
                        color: [0; 4],
                        text: Text(text),
                    });
                }
            }
            MetaserverEvent::BuddyList(entries) => {
                self.room.buddies = entries.into_iter().filter(|b| b.player_id != 0).collect();
                self.room.buddies_tab_enabled = !self.room.buddies.is_empty();
                if !self.room.buddies_tab_enabled && self.room.active_tab == RoomTab::Buddies {
                    self.room.active_tab = RoomTab::Players;
                }
                self.room.refresh_player_flags();
                self.room.buddies_rev = self.room.buddies_rev.wrapping_add(1);
                self.room.order_rev = self.room.order_rev.wrapping_add(1);
            }
            MetaserverEvent::OrderMemberList(members) => {
                self.room.order_members = members;
                self.room.order_tab_enabled =
                    self.room.order_id != 0 || !self.room.order_members.is_empty();
                if !self.room.order_tab_enabled && self.room.active_tab == RoomTab::Order {
                    self.room.active_tab = RoomTab::Players;
                }
                self.room.order_rev = self.room.order_rev.wrapping_add(1);
            }
            MetaserverEvent::PlayerSearchReply(entries) => {
                let results = self.decode_search_entries(&entries);
                if let MetaserverUi::FindPlayer(modal) = &mut self.ui {
                    modal.searching = false;
                    modal.selected = (!results.is_empty()).then_some(0);
                    modal.results = results;
                }
            }
            MetaserverEvent::BuddyQueryReply(entries) => {
                self.room.buddy_results = self.decode_search_entries(&entries);
                self.room.buddies_rev = self.room.buddies_rev.wrapping_add(1);
            }
            MetaserverEvent::OrderQueryReply(entries) => {
                self.room.order_results = self.decode_search_entries(&entries);
                self.room.order_rev = self.room.order_rev.wrapping_add(1);
            }
            MetaserverEvent::PlayerInfoReply(info) => {
                if let MetaserverUi::PlayerInfo(modal) = &mut self.ui
                    && modal.player_id == info.user_id
                {
                    modal.loading = false;
                    modal.city = Text(info.strings[3].clone());
                    modal.state = Text(info.strings[4].clone());
                    modal.country = Text(info.strings[5].clone());
                    modal.quote = Text(info.strings[6].clone());
                    modal.dirty = false;
                    modal.info = Some(info);
                }
            }
            MetaserverEvent::UrlPrompt { message, url, .. } => {
                self.ui = MetaserverUi::UrlPrompt(UrlPromptModal {
                    message: Text(message),
                    url: Text(url),
                });
            }
            MetaserverEvent::HostProxyConnect(proxy) => {
                if self.active_game_is_host() {
                    self.requests
                        .push(MetaserverRequest::HostProxyConnect(proxy));
                }
            }
            MetaserverEvent::ProtocolError(err) => {
                let message = Text(format!("Metaserver protocol error: {err}").into_bytes());
                self.pending_join = None;
                self.room.pending_room_id = None;
                self.clear_startup_target();
                if self.active_game.is_some() {
                    self.room.connected = false;
                    self.connection_lost_in_game = true;
                    return SessionBridge::NotifyLobbyDisconnected;
                }
                self.room.connected = false;
                self.requests.push(MetaserverRequest::Disconnect);
                self.ui = MetaserverUi::Error(MetaserverError {
                    message,
                    code: None,
                    return_to: ErrorReturn::MainMenu,
                });
            }
            MetaserverEvent::Disconnected => {
                self.pending_join = None;
                self.room.pending_room_id = None;
                self.room.connected = false;
                if self.active_game.is_some() {
                    self.connection_lost_in_game = true;
                    return SessionBridge::NotifyLobbyDisconnected;
                }
                if !matches!(
                    self.ui,
                    MetaserverUi::Hidden | MetaserverUi::Error(_) | MetaserverUi::ServerSelect(_)
                ) {
                    self.clear_startup_target();
                    self.ui = MetaserverUi::Error(MetaserverError {
                        message: Text(DISCONNECTED_NOTICE.to_vec()),
                        code: None,
                        return_to: ErrorReturn::MainMenu,
                    });
                }
            }
            MetaserverEvent::RoomBroadcastRaw(_)
            | MetaserverEvent::DirectedRaw { .. }
            | MetaserverEvent::GameSearchReply(_)
            | MetaserverEvent::UpdateInfo { .. }
            | MetaserverEvent::DataChunkRequest { .. } => {}
        }
        SessionBridge::None
    }

    pub(super) fn handle_server_message(&mut self, code: u32, text: Vec<u8>) -> SessionBridge {
        if code == message_code::ROOM_LOGIN_OK {
            return SessionBridge::None;
        }
        let message = if text.is_empty() {
            Text(default_message_for_code(code).to_vec())
        } else {
            Text(text)
        };
        match code {
            message_code::SERVER_DOWN
            | message_code::OLD_VERSION
            | message_code::BAD_AUTH
            | message_code::INVALID_TOKEN
            | message_code::ALREADY_LOGGED_IN
            | message_code::ACCOUNT_LOCKED
            | message_code::UNSUPPORTED_SERVER
            | message_code::GUEST_NOT_ALLOWED
            | message_code::GUEST_NAME_TAKEN => {
                self.pending_join = None;
                self.startup_join_waiting_room = None;
                self.startup_join_wait_started_ms = None;
                self.pending_room_entry_error = None;
                self.preserve_last_room_once = false;
                self.room.connected = false;
                self.requests.push(MetaserverRequest::Disconnect);
                self.ui = MetaserverUi::Error(MetaserverError {
                    message,
                    code: Some(code),
                    return_to: ErrorReturn::NetPlayer,
                });
            }
            message_code::ROOM_FULL => {
                self.pending_join = None;
                self.room.pending_room_id = None;
                if !self.room.connected
                    && let Some(target_room_id) =
                        self.startup_target.as_ref().and_then(|t| t.room_id)
                    && matches!(
                        self.ui,
                        MetaserverUi::Connecting(MetaserverConnecting {
                            stage: ConnectStage::EnteringRoom { room_id },
                            ..
                        }) if room_id == target_room_id
                    )
                {
                    if let Some(entry) = self
                        .room
                        .rooms
                        .iter_mut()
                        .find(|r| r.info.room_id == target_room_id)
                    {
                        entry.is_full = true;
                    }
                    self.clear_startup_target();
                    if let Some(fallback) = self.pick_fallback_room_excluding(Some(target_room_id))
                    {
                        self.pending_room_meta =
                            Some((fallback.room_id, fallback.room_type, fallback.room_flags));
                        self.pending_room_entry_error = Some(MetaserverError {
                            message: Text(
                                format!("Requested metaserver room {target_room_id} is full.")
                                    .into_bytes(),
                            ),
                            code: Some(code),
                            return_to: ErrorReturn::Room,
                        });
                        self.preserve_last_room_once = true;
                        self.ui = MetaserverUi::Connecting(MetaserverConnecting {
                            stage: ConnectStage::EnteringRoom {
                                room_id: fallback.room_id,
                            },
                            message: Text(b"Entering room...".to_vec()),
                            host: fallback.host.clone(),
                            port: fallback.port,
                        });
                        self.requests.push(MetaserverRequest::ConnectRoom(fallback));
                        return SessionBridge::None;
                    }
                }
                let return_to = if self.room.connected {
                    self.room.rooms_rev = self.room.rooms_rev.wrapping_add(1);
                    ErrorReturn::Room
                } else {
                    self.requests.push(MetaserverRequest::Disconnect);
                    ErrorReturn::NetPlayer
                };
                self.ui = MetaserverUi::Error(MetaserverError {
                    message,
                    code: Some(code),
                    return_to,
                });
            }
            _ => {
                if self.room.connected {
                    self.room.push_chat(RoomChatLine {
                        kind: RoomChatKind::ServerNotice,
                        sender_id: None,
                        sender_name: Text::default(),
                        color: [0; 4],
                        text: message,
                    });
                } else {
                    self.requests.push(MetaserverRequest::Disconnect);
                    self.ui = MetaserverUi::Error(MetaserverError {
                        message,
                        code: Some(code),
                        return_to: ErrorReturn::NetPlayer,
                    });
                }
            }
        }
        SessionBridge::None
    }

    pub(super) fn update_rooms(&mut self, rooms: &[RoomInfo]) {
        let max_players = i32::from(self.room.max_players_per_room);
        self.room.rooms = rooms
            .iter()
            .map(|&info| RoomEntry {
                info,
                name: self.config.room_name(info.room_id),
                is_ranked: info.room_type == ROOM_TYPE_RANKED,
                is_tournament: info.room_type == ROOM_TYPE_TOURNAMENT,
                supports_film_stream: info.supports_recording_stream(),
                is_full: max_players > 0 && i32::from(info.player_count) >= max_players,
                is_locked: info.room_flags & ROOM_FLAG_LOCKED != 0,
            })
            .collect();
        if let Some(active_id) = self.room.active_room_id
            && let Some(entry) = self.room.rooms.iter().find(|r| r.info.room_id == active_id)
        {
            self.room.active_room_type = entry.info.room_type;
            self.room.active_room_flags = entry.info.room_flags;
        }
        self.room.rooms_rev = self.room.rooms_rev.wrapping_add(1);
    }

    pub(super) fn refresh_room_names(&mut self) {
        for room in &mut self.room.rooms {
            room.name = self.config.room_name(room.info.room_id);
        }
        self.room.rooms_rev = self.room.rooms_rev.wrapping_add(1);
    }

    pub(super) fn refresh_room_full_flags(&mut self) {
        let max_players = i32::from(self.room.max_players_per_room);
        if max_players <= 0 {
            return;
        }
        for room in &mut self.room.rooms {
            room.is_full = i32::from(room.info.player_count) >= max_players;
        }
        self.room.rooms_rev = self.room.rooms_rev.wrapping_add(1);
    }

    pub(super) fn clear_and_take_startup_target(&mut self) -> Option<MetaserverStartupTarget> {
        self.startup_join_waiting_room = None;
        self.startup_join_wait_started_ms = None;
        self.pending_room_entry_error = None;
        self.startup_target.take()
    }

    pub(super) fn room_target_of(&self, info: &RoomInfo) -> RoomTarget {
        RoomTarget {
            room_id: info.room_id,
            host: info.resolve_host(&self.login_host),
            port: info.port,
            room_type: info.room_type,
            room_flags: info.room_flags,
        }
    }

    pub(super) fn pick_fallback_room_excluding(
        &self,
        excluded_room_id: Option<i16>,
    ) -> Option<RoomTarget> {
        let usable =
            |r: &&RoomEntry| excluded_room_id != Some(r.info.room_id) && !r.is_locked && !r.is_full;
        let chosen = self
            .config
            .settings
            .last_room
            .and_then(|last| {
                self.room
                    .rooms
                    .iter()
                    .find(|r| r.info.room_id == last && usable(r))
            })
            .or_else(|| self.room.rooms.iter().find(usable))?;
        Some(self.room_target_of(&chosen.info))
    }

    pub(super) fn pick_initial_room(&mut self, rooms: &[RoomInfo]) -> Option<RoomTarget> {
        if let Some(target_room_id) = self.startup_target.as_ref().and_then(|t| t.room_id) {
            let entry = self
                .room
                .rooms
                .iter()
                .find(|r| r.info.room_id == target_room_id);
            if let Some(entry) = entry
                && !entry.is_locked
                && !entry.is_full
            {
                let target = self.room_target_of(&entry.info);
                self.preserve_last_room_once = true;
                return Some(target);
            }
            let err = match entry {
                None => MetaserverError {
                    message: Text(
                        format!("Requested metaserver room {target_room_id} is unavailable.")
                            .into_bytes(),
                    ),
                    code: None,
                    return_to: ErrorReturn::Room,
                },
                Some(e) if e.is_locked => MetaserverError {
                    message: Text(
                        format!("Requested metaserver room {target_room_id} is locked.")
                            .into_bytes(),
                    ),
                    code: None,
                    return_to: ErrorReturn::Room,
                },
                Some(_) => MetaserverError {
                    message: Text(
                        format!("Requested metaserver room {target_room_id} is full.").into_bytes(),
                    ),
                    code: Some(message_code::ROOM_FULL),
                    return_to: ErrorReturn::Room,
                },
            };
            self.clear_startup_target();
            if let Some(fallback) = self.pick_fallback_room_excluding(Some(target_room_id)) {
                self.pending_room_entry_error = Some(err);
                self.preserve_last_room_once = true;
                return Some(fallback);
            }
            if !rooms.is_empty() {
                self.pending_room_entry_error = Some(err);
            }
            return None;
        }
        let chosen = self
            .config
            .settings
            .last_room
            .and_then(|last| {
                rooms
                    .iter()
                    .find(|r| r.room_id == last && r.room_flags & ROOM_FLAG_LOCKED == 0)
            })
            .or_else(|| rooms.iter().find(|r| r.room_flags & ROOM_FLAG_LOCKED == 0))
            .or_else(|| rooms.first())?;
        Some(self.room_target_of(chosen))
    }

    pub(super) fn apply_player_list(&mut self, entries: &[PlayerListEntry]) {
        for entry in entries {
            let id = entry.aux.player_id;
            match entry.aux.verb {
                verb::DELETE => {
                    self.room.players.retain(|p| p.player_id != id);
                    if self.room.selected_player == Some(id) {
                        self.room.selected_player = None;
                    }
                }
                verb::ADD | verb::CHANGE => {
                    let parsed = entry.player_data().unwrap_or_default();
                    let player = RoomPlayer {
                        player_id: id,
                        room_id: entry.aux.room_id,
                        name: Text(parsed.name),
                        team_name: Text(parsed.team_name),
                        icon_index: parsed.icon_index,
                        caste_index: parsed.caste_index,
                        rank_icon: effective_rank_icon(&entry.aux),
                        ranking: entry.aux.ranking,
                        order_id: entry.aux.order_id,
                        flags: entry.aux.flags,
                        colors: parsed.colors,
                        in_game: parsed.in_game != 0,
                        is_admin: entry.aux.flags & PLAYER_FLAG_ADMIN != 0,
                        is_guest: entry.aux.flags & PLAYER_FLAG_GUEST != 0,
                        is_buddy: self.room.is_buddy(id),
                        is_gagged: self.room.is_gagged(id),
                        version: parsed.version,
                        build: parsed.build,
                    };
                    if let Some(existing) = self.room.players.iter_mut().find(|p| p.player_id == id)
                    {
                        *existing = player;
                    } else {
                        self.room.players.push(player);
                    }
                }
                _ => {}
            }
        }
        self.room.players.sort_by(|a, b| {
            b.rank_icon
                .cmp(&a.rank_icon)
                .then_with(|| a.name.0.cmp(&b.name.0))
                .then_with(|| a.player_id.cmp(&b.player_id))
        });
        if let Some(target_id) = self.pending_select_player
            && self.room.player(target_id).is_some()
        {
            self.room.active_tab = RoomTab::Players;
            self.room.selected_player = Some(target_id);
            self.pending_select_player = None;
        }
        self.room.players_rev = self.room.players_rev.wrapping_add(1);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_game_list(
        &mut self,
        entries: &[GameListEntry],
        game_kind: GameKind,
        installed_plugins: &[Plugin],
        foundation_checksum: u32,
        tfl_data: DataChecksums,
        tfl_external_plugins: &[TflExternalPlugin],
        hosted_game_name: Option<&[u8]>,
    ) {
        let fallback_host = self
            .room
            .active_room()
            .map(|r| r.info.resolve_host(&self.login_host))
            .unwrap_or_else(|| self.login_host.clone());
        let active_room_id = self.room.active_room_id.unwrap_or(0);
        let host_user_id = (self.room.user_id != 0).then_some(self.room.user_id);
        let expected_name = hosted_game_name.map(normalized_wire_game_name);
        let mut fallback_game_id = None;
        for entry in entries {
            let game_id = entry.aux.game_id;
            match u16::from(entry.aux.verb) {
                verb::DELETE => {
                    self.room.games.retain(|g| g.game_id != game_id);
                    if self.room.selected_game == Some(game_id) {
                        self.room.selected_game = None;
                    }
                    if let Some(ctx) = &mut self.active_game
                        && ctx.is_host
                        && ctx.game_id != 0
                        && ctx.game_id == game_id
                    {
                        ctx.game_id = 0;
                    }
                    if fallback_game_id == Some(game_id) {
                        fallback_game_id = None;
                    }
                }
                verb::ADD | verb::CHANGE => {
                    let Ok(blob) = entry.game_blob() else {
                        continue;
                    };
                    let blob_kind = blob.game_kind();
                    let (description, blob_room_id) = blob.to_game_description();
                    let room_id = if blob_room_id != 0 {
                        blob_room_id
                    } else {
                        active_room_id
                    };
                    if let Some(ctx) = &mut self.active_game
                        && ctx.is_host
                        && ctx.game_id == 0
                        && entry.aux.port == ctx.port
                        && blob_kind == ctx.game_kind
                        && expected_name
                            .is_some_and(|n| n == normalized_wire_game_name(&description.game_name))
                        && host_user_id.is_none_or(|uid| {
                            entry.aux.creating_player_id == 0 || entry.aux.creating_player_id == uid
                        })
                    {
                        if host_user_id.is_none_or(|uid| entry.aux.creating_player_id == uid) {
                            ctx.game_id = game_id;
                            fallback_game_id = None;
                        } else if fallback_game_id.is_none() {
                            fallback_game_id = Some(game_id);
                        }
                    }
                    let host_address = if entry.aux.host_ip != 0 && entry.aux.host_ip != u32::MAX {
                        let [a, b, c, d] = entry.aux.host_ip.to_be_bytes();
                        format!("{a}.{b}.{c}.{d}")
                    } else {
                        fallback_host.clone()
                    };
                    let incompatible = check_game_compatibility_with_tfl(
                        &description,
                        game_kind,
                        installed_plugins,
                        foundation_checksum,
                        tfl_data,
                        tfl_external_plugins,
                    );
                    let game = RoomGame {
                        game_id,
                        creating_player_id: entry.aux.creating_player_id,
                        host_ip: entry.aux.host_ip,
                        host_address,
                        port: entry.aux.port,
                        scoring: description.parameters.game_type as u8,
                        seconds_remaining: entry.aux.seconds_remaining,
                        room_id,
                        has_password: description.flags & FLAG_PASSWORD != 0,
                        in_progress: description.flags & GAME_FLAG_IN_PROGRESS != 0,
                        allows_midgame: description.flags & GAME_FLAG_MIDGAME_ALLOWED != 0,
                        is_closed: description.flags & GAME_FLAG_CLOSED != 0,
                        description,
                        incompatible,
                    };
                    if let Some(existing) =
                        self.room.games.iter_mut().find(|g| g.game_id == game_id)
                    {
                        *existing = game;
                    } else {
                        self.room.games.push(game);
                    }
                }
                _ => {}
            }
        }
        if let Some(ctx) = &mut self.active_game
            && ctx.is_host
            && ctx.game_id == 0
            && let Some(id) = fallback_game_id
        {
            ctx.game_id = id;
        }
        self.room.games_rev = self.room.games_rev.wrapping_add(1);
    }

    pub(super) fn decode_search_entries(
        &self,
        entries: &[PlayerSearchEntry],
    ) -> Vec<SearchPlayerResult> {
        entries
            .iter()
            .map(|entry| {
                let parsed = entry.player_data().unwrap_or_default();
                let room_id = entry.room_id as i16;
                SearchPlayerResult {
                    player_id: entry.aux.player_id,
                    room_id,
                    room_name: self.config.room_name(room_id),
                    name: Text(parsed.name),
                    team_name: Text(parsed.team_name),
                    rank_icon: effective_rank_icon(&entry.aux),
                    order_id: entry.aux.order_id,
                    flags: entry.aux.flags,
                    in_game: parsed.in_game != 0,
                    colors: parsed.colors,
                }
            })
            .collect()
    }
}
