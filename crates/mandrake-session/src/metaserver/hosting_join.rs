use mandrake_net::game_description::{GameDescription, Plugin};
use mandrake_net::game_kind::GameKind;
use mandrake_net::metaserver::wire::player_mode;

use super::MetaserverSession;
use super::compat::{build_hosted_game_blob, check_game_compatibility_with_tfl};
use super::protocol::{
    MetaserverGameContext, MetaserverRequest, MetaserverUi, PendingMetaserverJoin, SessionBridge,
};
use super::types::{
    ErrorReturn, GameIncompatibility, GamePasswordPrompt, MetaserverError, MissingPluginsModal,
};
use super::wire_state::DISCONNECTED_NOTICE;
use crate::net::{DataChecksums, TflExternalPlugin};
use crate::text::Text;

impl MetaserverSession {
    pub(crate) fn recompute_game_compatibility(
        &mut self,
        game_kind: GameKind,
        installed_plugins: &[Plugin],
        foundation_checksum: u32,
        tfl_data: DataChecksums,
        tfl_external_plugins: &[TflExternalPlugin],
    ) {
        for game in &mut self.room.games {
            game.incompatible = check_game_compatibility_with_tfl(
                &game.description,
                game_kind,
                installed_plugins,
                foundation_checksum,
                tfl_data,
                tfl_external_plugins,
            );
        }
        if let MetaserverUi::MissingPlugins(modal) = &mut self.ui
            && let Some(game) = self.room.games.iter().find(|g| g.game_id == modal.game_id)
        {
            match &game.incompatible {
                Some(GameIncompatibility::MissingPlugins(missing)) => {
                    modal.plugins = missing.clone();
                }
                None => {
                    modal.plugins.clear();
                }
                Some(_) => {}
            }
        }
    }

    pub(crate) fn on_host_listening(&mut self, description: &GameDescription, locked: bool) {
        let Some(ctx) = &mut self.active_game else {
            return;
        };
        if !ctx.is_host || !self.room.connected {
            return;
        }
        let room_id = ctx.room_id;
        let port = ctx.port;
        let game_kind = ctx.game_kind;
        ctx.game_advertised = true;
        ctx.in_progress = false;
        let blob = build_hosted_game_blob(description, room_id, game_kind, locked, false);
        self.requests.push(MetaserverRequest::SetInGame(true));
        self.requests.push(MetaserverRequest::SyncGameAdd {
            port,
            order_index: 0,
            blob: Box::new(blob),
        });
    }

    pub(crate) fn on_host_failed(&mut self, reason: Text) {
        self.active_game = None;
        self.room.autohost_armed = false;
        if self.room.connected {
            self.ui = MetaserverUi::Error(MetaserverError {
                message: reason,
                code: None,
                return_to: ErrorReturn::Room,
            });
        } else {
            self.ui = MetaserverUi::Error(MetaserverError {
                message: reason,
                code: None,
                return_to: ErrorReturn::MainMenu,
            });
        }
    }

    pub(crate) fn sync_hosted_game(&mut self, description: &GameDescription, locked: bool) {
        let Some(ctx) = &self.active_game else {
            return;
        };
        if !ctx.is_host || !ctx.game_advertised || !self.room.connected {
            return;
        }
        let blob = build_hosted_game_blob(
            description,
            ctx.room_id,
            ctx.game_kind,
            locked,
            ctx.in_progress,
        );
        self.requests.push(MetaserverRequest::SyncGameUpdate {
            port: ctx.port,
            order_index: 0,
            blob: Box::new(blob),
        });
    }

    pub(crate) fn on_game_starting(
        &mut self,
        description: &GameDescription,
        locked: bool,
        player_metaserver_ids: Vec<u32>,
    ) {
        let Some(ctx) = &mut self.active_game else {
            return;
        };
        if !self.room.connected {
            return;
        }
        self.requests
            .push(MetaserverRequest::SetPlayerMode(player_mode::DEAF));
        if ctx.is_host {
            ctx.in_progress = true;
            if ctx.game_advertised {
                let blob =
                    build_hosted_game_blob(description, ctx.room_id, ctx.game_kind, locked, true);
                self.requests.push(MetaserverRequest::SyncGameUpdate {
                    port: ctx.port,
                    order_index: 0,
                    blob: Box::new(blob),
                });
            }
            self.requests.push(MetaserverRequest::ResetScoring);
            self.requests.push(MetaserverRequest::SendGamePlayerList {
                game_id: ctx.game_id,
                player_ids: player_metaserver_ids,
            });
            self.requests.push(MetaserverRequest::SendStartGame {
                game_id: ctx.game_id,
                time_limit_secs: description.time_limit_secs(),
            });
            if ctx.recording_stream_allowed && !ctx.recording_stream_active {
                ctx.recording_stream_active = true;
                self.requests
                    .push(MetaserverRequest::SetRecordingStream(true));
            }
        }
    }

    pub(crate) fn on_game_map_over(&mut self) {
        let Some(ctx) = &mut self.active_game else {
            return;
        };
        if ctx.is_host && ctx.recording_stream_active {
            ctx.recording_stream_active = false;
            self.requests
                .push(MetaserverRequest::SetRecordingStream(false));
        }
    }

    pub(crate) fn on_return_to_lobby_after_game(
        &mut self,
        description: &GameDescription,
        locked: bool,
    ) {
        let Some(ctx) = &mut self.active_game else {
            return;
        };
        if !self.room.connected {
            return;
        }
        self.requests
            .push(MetaserverRequest::SetPlayerMode(player_mode::NORMAL));
        if ctx.is_host {
            ctx.in_progress = false;
            if ctx.recording_stream_active {
                ctx.recording_stream_active = false;
                self.requests
                    .push(MetaserverRequest::SetRecordingStream(false));
            }
            if ctx.game_advertised {
                let blob =
                    build_hosted_game_blob(description, ctx.room_id, ctx.game_kind, locked, false);
                self.requests.push(MetaserverRequest::SyncGameUpdate {
                    port: ctx.port,
                    order_index: 0,
                    blob: Box::new(blob),
                });
            }
        }
    }

    pub(crate) fn on_join_failed(&mut self, message: Text) -> bool {
        if !self.return_to_room() {
            return false;
        }
        if matches!(self.ui, MetaserverUi::Room) {
            self.ui = MetaserverUi::Error(MetaserverError {
                message,
                code: None,
                return_to: ErrorReturn::Room,
            });
        }
        true
    }

    pub(crate) fn return_to_room(&mut self) -> bool {
        let Some(ctx) = self.active_game.take() else {
            return false;
        };
        self.room.autohost_armed = false;
        let lost = std::mem::take(&mut self.connection_lost_in_game);
        if self.room.connected && !lost {
            if ctx.is_host {
                if ctx.recording_stream_active {
                    self.requests
                        .push(MetaserverRequest::SetRecordingStream(false));
                }
                if ctx.game_advertised {
                    self.requests.push(MetaserverRequest::SyncGameRemove);
                }
            }
            self.requests
                .push(MetaserverRequest::SetPlayerMode(player_mode::NORMAL));
            self.requests.push(MetaserverRequest::SetInGame(false));
            self.requests.push(MetaserverRequest::RequestFullUpdate);
            self.ui = MetaserverUi::Room;
        } else {
            self.room.connected = false;
            self.ui = MetaserverUi::Error(MetaserverError {
                message: Text(DISCONNECTED_NOTICE.to_vec()),
                code: None,
                return_to: ErrorReturn::MainMenu,
            });
        }
        true
    }

    pub(super) fn recording_stream_active(&self) -> bool {
        self.room.connected
            && self
                .active_game
                .as_ref()
                .is_some_and(|ctx| ctx.is_host && ctx.recording_stream_active)
    }

    pub(super) fn begin_host(
        &mut self,
        game_kind: GameKind,
        name: Text,
        password: Text,
        port: u16,
        room_id: i16,
        autohost: bool,
    ) -> SessionBridge {
        let recording_stream_allowed =
            game_kind == GameKind::Myth2 && self.room.supports_recording_stream();
        self.room.autohost_armed = autohost;
        self.connection_lost_in_game = false;
        self.active_game = Some(MetaserverGameContext {
            is_host: true,
            game_kind,
            game_id: 0,
            port,
            room_id,
            autohost,
            game_advertised: false,
            in_progress: false,
            recording_stream_allowed,
            recording_stream_active: false,
        });
        self.requests
            .push(MetaserverRequest::ConfigureGameTransport {
                on_metaserver: true,
                use_greeting: false,
                autohost,
            });
        SessionBridge::LaunchHost {
            name,
            password,
            port,
            room_id,
            autohost,
        }
    }

    pub(super) fn attempt_join_game(&mut self, game_kind: GameKind, game_id: u32) -> SessionBridge {
        self.attempt_join_game_with_fetch(game_kind, game_id)
    }

    pub(crate) fn join_game_after_plugin_fetch(
        &mut self,
        game_kind: GameKind,
        game_id: u32,
    ) -> SessionBridge {
        let ok = match &self.ui {
            MetaserverUi::Room => true,
            MetaserverUi::MissingPlugins(modal) => modal.game_id == game_id,
            _ => false,
        };
        if !ok {
            return SessionBridge::None;
        }
        self.ui = MetaserverUi::Room;
        self.attempt_join_game_with_fetch(game_kind, game_id)
    }

    pub(super) fn attempt_join_game_with_fetch(
        &mut self,
        game_kind: GameKind,
        game_id: u32,
    ) -> SessionBridge {
        let Some(game) = self.room.game(game_id).cloned() else {
            return SessionBridge::None;
        };
        if let Some(incompat) = &game.incompatible {
            if game_kind == GameKind::Myth2
                && let GameIncompatibility::MissingPlugins(missing) = incompat
                && !game.is_closed
                && (!game.in_progress || game.allows_midgame)
            {
                self.ui = MetaserverUi::MissingPlugins(MissingPluginsModal {
                    game_id,
                    plugins: missing.clone(),
                });
                return SessionBridge::None;
            }
            self.ui = MetaserverUi::Error(MetaserverError {
                message: incompat.message(),
                code: None,
                return_to: ErrorReturn::Room,
            });
            return SessionBridge::None;
        }
        if game.is_closed {
            self.ui = MetaserverUi::Error(MetaserverError {
                message: Text(b"That game is closed to new players.".to_vec()),
                code: None,
                return_to: ErrorReturn::Room,
            });
            return SessionBridge::None;
        }
        if game.in_progress && !game.allows_midgame {
            self.ui = MetaserverUi::Error(MetaserverError {
                message: Text(b"That game is already in progress.".to_vec()),
                code: None,
                return_to: ErrorReturn::Room,
            });
            return SessionBridge::None;
        }
        if game.has_password {
            self.ui = MetaserverUi::PasswordPrompt(GamePasswordPrompt {
                game_id: game.game_id,
                game_name: Text(game.description.game_name.clone()),
                host_address: game.host_address,
                port: game.port,
                target_room_id: game.room_id,
                password: Text::default(),
            });
            return SessionBridge::None;
        }
        self.proceed_join(
            game_kind,
            game.game_id,
            game.host_address,
            game.port,
            game.room_id,
            Text::default(),
        )
    }

    pub(super) fn proceed_join(
        &mut self,
        game_kind: GameKind,
        game_id: u32,
        host_address: String,
        port: u16,
        target_room_id: i16,
        password: Text,
    ) -> SessionBridge {
        let current_room = self.room.active_room_id;
        if current_room.is_some()
            && current_room != Some(target_room_id)
            && self
                .room
                .rooms
                .iter()
                .any(|r| r.info.room_id == target_room_id)
        {
            self.pending_join = Some(PendingMetaserverJoin {
                game_id,
                host_address,
                port,
                password,
                target_room_id,
            });
            self.switch_room(target_room_id);
            return SessionBridge::None;
        }

        let room_id = current_room.unwrap_or(target_room_id);
        self.connection_lost_in_game = false;
        self.active_game = Some(MetaserverGameContext {
            is_host: false,
            game_kind,
            game_id,
            port,
            room_id,
            autohost: false,
            game_advertised: false,
            in_progress: false,
            recording_stream_allowed: false,
            recording_stream_active: false,
        });
        self.requests
            .push(MetaserverRequest::ConfigureGameTransport {
                on_metaserver: true,
                use_greeting: false,
                autohost: false,
            });
        self.requests.push(MetaserverRequest::SetInGame(true));
        let address = Text(format!("{host_address}:{port}").into_bytes());
        SessionBridge::LaunchJoin { address, password }
    }
}
