mod actions;
mod compat;
mod config;
mod hosting_join;
mod protocol;
mod types;
mod wire_state;

pub use mandrake_net::metaserver::client::{
    LoginConfig, MetaserverEvent, RoomMoveRequest, RoomTarget,
};
pub use mandrake_net::metaserver::wire::{
    BUDDY_LIST_SLOTS, BuddyEntry, CHAT_FLAG_LOCAL_ECHO, CHAT_FLAG_WHISPER, ChatPacket,
    DEFAULT_LOGIN_PORT, GameListEntry, GamePlayerTeams, GameScorePacket, HostProxyConnect,
    MetaserverGameBlob, MetaserverPlayerData, OrderMember, PLAYER_FLAG_ADMIN, PLAYER_FLAG_GUEST,
    PLAYER_FLAG_SPECIAL_RANK, PlayerAuxData, PlayerInfoReply, PlayerListEntry, PlayerSearchEntry,
    RoomInfo, SCORE_DATUM_COUNT, message_code, player_mode, verb,
};
use mandrake_net::player_data::Appearance;

pub use compat::{
    build_hosted_game_blob, check_game_compatibility, check_game_compatibility_with_tfl,
    normalized_wire_game_name,
};
pub use config::*;
pub(crate) use protocol::SessionBridge;
pub use protocol::{MetaserverAction, MetaserverRequest, MetaserverSessionEvent};
pub use types::*;

#[cfg(test)]
use crate::net::DataChecksums;
#[cfg(test)]
use crate::text::Text;
use compat::effective_rank_icon;
#[cfg(test)]
use mandrake_net::game_kind::GameKind;
use protocol::{MetaserverGameContext, MetaserverUi, PendingMetaserverJoin};

#[derive(Debug)]
pub struct MetaserverSession {
    config: MetaserverConfig,
    ui: MetaserverUi,
    room: MetaserverRoom,
    login_host: String,
    canonical_player: Option<MetaserverPlayerData>,
    canonical_aux: Option<PlayerAuxData>,
    active_game: Option<MetaserverGameContext>,
    pending_join: Option<PendingMetaserverJoin>,
    pending_select_player: Option<u32>,
    startup_target: Option<MetaserverStartupTarget>,
    startup_join_waiting_room: Option<i16>,
    startup_join_wait_started_ms: Option<u64>,
    pending_room_entry_error: Option<MetaserverError>,
    pending_room_meta: Option<(i16, i16, u16)>,
    transient_connect: bool,
    preserve_last_room_once: bool,
    connection_lost_in_game: bool,
    last_tab_refresh_ms: u64,
    requests: Vec<MetaserverRequest>,
    auto_fetch_plugins: bool,
}

impl MetaserverSession {
    pub fn new(config: MetaserverConfig) -> Self {
        Self {
            config,
            ui: MetaserverUi::Hidden,
            room: MetaserverRoom::default(),
            login_host: String::new(),
            canonical_player: None,
            canonical_aux: None,
            active_game: None,
            pending_join: None,
            pending_select_player: None,
            startup_target: None,
            startup_join_waiting_room: None,
            startup_join_wait_started_ms: None,
            pending_room_entry_error: None,
            pending_room_meta: None,
            transient_connect: false,
            preserve_last_room_once: false,
            connection_lost_in_game: false,
            last_tab_refresh_ms: 0,
            requests: Vec::new(),
            auto_fetch_plugins: false,
        }
    }

    pub fn set_startup_target(&mut self, target: Option<MetaserverStartupTarget>) {
        self.startup_target = target;
        self.startup_join_waiting_room = None;
        self.startup_join_wait_started_ms = None;
        self.pending_room_entry_error = None;
    }

    pub fn startup_target(&self) -> Option<&MetaserverStartupTarget> {
        self.startup_target.as_ref()
    }

    pub(super) fn clear_startup_target(&mut self) {
        self.startup_target = None;
        self.startup_join_waiting_room = None;
        self.startup_join_wait_started_ms = None;
        self.pending_room_entry_error = None;
    }

    pub fn set_auto_fetch_plugins(&mut self, enabled: bool) {
        self.auto_fetch_plugins = enabled;
        self.room.auto_fetch_plugins = enabled;
    }

    pub fn update_config(&mut self, config: MetaserverConfig) {
        self.config = config;
        self.refresh_room_names();
    }

    pub fn config(&self) -> &MetaserverConfig {
        &self.config
    }

    pub fn settings(&self) -> &MetaserverSettings {
        &self.config.settings
    }

    pub fn room(&self) -> &MetaserverRoom {
        &self.room
    }

    pub fn connected(&self) -> bool {
        self.room.connected
    }

    pub fn user_id(&self) -> u32 {
        self.room.user_id
    }

    pub fn rank_icon(&self) -> i16 {
        self.canonical_aux.map_or(-1, |a| effective_rank_icon(&a))
    }

    pub fn canonical_appearance(&self) -> Option<Appearance> {
        let mut appearance = self.canonical_player.as_ref()?.to_appearance();
        if let Some(aux) = self.canonical_aux {
            appearance.rank = effective_rank_icon(&aux);
        }
        Some(appearance)
    }

    pub fn active_game_is_metaserver(&self) -> bool {
        self.active_game.is_some()
    }

    pub fn active_game_is_host(&self) -> bool {
        self.active_game.as_ref().is_some_and(|g| g.is_host)
    }

    pub fn autohost_armed(&self) -> bool {
        self.active_game.as_ref().is_some_and(|g| g.autohost)
    }

    pub fn connection_lost_in_game(&self) -> bool {
        self.connection_lost_in_game
    }

    pub fn drain_requests(&mut self) -> Vec<MetaserverRequest> {
        std::mem::take(&mut self.requests)
    }

    pub fn screen(&self) -> Option<MetaserverScreen<'_>> {
        if self.active_game.is_some() {
            return None;
        }
        match &self.ui {
            MetaserverUi::Hidden => None,
            MetaserverUi::ServerSelect(s) => Some(MetaserverScreen::ServerSelect(s)),
            MetaserverUi::Connecting(c) => Some(MetaserverScreen::Connecting(c)),
            MetaserverUi::Error(e) => {
                let under =
                    (self.room.connected && e.return_to == ErrorReturn::Room).then_some(&self.room);
                Some(MetaserverScreen::Error(under, e))
            }
            MetaserverUi::Room => Some(MetaserverScreen::Room(&self.room)),
            MetaserverUi::PasswordPrompt(p) => {
                Some(MetaserverScreen::PasswordPrompt(&self.room, p))
            }
            MetaserverUi::FindPlayer(f) => Some(MetaserverScreen::FindPlayer(&self.room, f)),
            MetaserverUi::PlayerInfo(i) => Some(MetaserverScreen::PlayerInfo(&self.room, i)),
            MetaserverUi::UrlPrompt(u) => {
                let under = self.room.connected.then_some(&self.room);
                Some(MetaserverScreen::UrlPrompt(under, u))
            }
            MetaserverUi::MissingPlugins(m) => {
                Some(MetaserverScreen::MissingPlugins(&self.room, m))
            }
        }
    }
}

#[cfg(test)]
mod debug_redaction_tests {
    use super::*;

    fn assert_redacted(rendered: &str, raw_bytes: &[u8], plaintext: &str) {
        assert!(rendered.contains("<REDACTED>"), "{rendered}");
        assert!(!rendered.contains(plaintext), "{rendered}");
        assert!(!rendered.contains(&format!("{raw_bytes:?}")), "{rendered}");
    }

    #[test]
    fn metaserver_types_redact_passwords_in_debug() {
        let secret = "hunter2secret";
        let secret_bytes = secret.as_bytes();

        let mut settings = MetaserverSettings {
            login: Text(b"Alric".to_vec()),
            save_password: true,
            ..MetaserverSettings::default()
        };
        settings.set_password_plaintext(secret_bytes);
        let encoded = settings.encoded_password.clone();
        assert_redacted(&format!("{settings:?}"), &encoded, secret);

        let update_login = MetaserverAction::UpdateLogin {
            login: Text(b"Alric".to_vec()),
            password: Some(Text(secret_bytes.to_vec())),
            save_password: true,
            update_appearance: false,
        };
        assert_redacted(&format!("{update_login:?}"), secret_bytes, secret);

        let connect = MetaserverAction::Connect {
            login: Text(b"Alric".to_vec()),
            password: Text(secret_bytes.to_vec()),
            guest: false,
            save_password: true,
            update_appearance: false,
        };
        assert_redacted(&format!("{connect:?}"), secret_bytes, secret);

        let connect_transient = MetaserverAction::ConnectTransient {
            login: Text(b"Alric".to_vec()),
            password: Text(secret_bytes.to_vec()),
            guest: false,
            update_appearance: false,
        };
        assert_redacted(&format!("{connect_transient:?}"), secret_bytes, secret);

        let startup_host = MetaserverStartupAction::HostGame {
            name: Text(b"Game".to_vec()),
            password: Text(secret_bytes.to_vec()),
            port: 3453,
            autohost: false,
        };
        assert_redacted(&format!("{startup_host:?}"), secret_bytes, secret);

        let host_game = MetaserverAction::HostGame {
            name: Text(b"Game".to_vec()),
            password: Text(secret_bytes.to_vec()),
            port: 3453,
            autohost: false,
        };
        assert_redacted(&format!("{host_game:?}"), secret_bytes, secret);

        let submit_pw = MetaserverAction::SubmitGamePassword(Text(secret_bytes.to_vec()));
        assert_redacted(&format!("{submit_pw:?}"), secret_bytes, secret);

        let prompt = GamePasswordPrompt {
            game_id: 1,
            game_name: Text(b"Game".to_vec()),
            host_address: "127.0.0.1".to_owned(),
            port: 3453,
            target_room_id: 0,
            password: Text(secret_bytes.to_vec()),
        };
        assert_redacted(&format!("{prompt:?}"), secret_bytes, secret);

        let connect_req = MetaserverRequest::ConnectLogin {
            host: "example.invalid".to_owned(),
            port: DEFAULT_LOGIN_PORT,
            config: LoginConfig {
                login: b"Alric".to_vec(),
                password: secret_bytes.to_vec(),
                ..LoginConfig::default()
            },
        };
        assert_redacted(&format!("{connect_req:?}"), secret_bytes, secret);
    }
}

#[cfg(test)]
mod game_flag_tests {
    use super::*;

    /// The flags word is what original Myth II hosts send: 0x21 is a game in progress that can
    /// still be joined.
    #[test]
    fn listings_read_the_original_games_flags() {
        for (flags, in_progress, midgame, closed, password) in [
            (0x00, false, false, false, false),
            (0x21, true, true, false, false),
            (0x01, true, false, false, false),
            (0x11, true, false, true, false),
            (0x02, false, false, false, true),
        ] {
            let mut description =
                crate::net::host_description(&Text(b"Game".to_vec()), &Text::default(), 0);
            description.flags = flags;
            let blob = MetaserverGameBlob::from_game_description_for_kind(
                &description,
                1,
                GameKind::Myth2,
            );
            let mut entry = GameListEntry {
                aux: mandrake_net::metaserver::wire::GameAuxData::default(),
                raw_data: blob.to_bytes(),
            };
            entry.aux.game_id = 7;

            let mut session = MetaserverSession::new(MetaserverConfig::default());
            session.apply_game_list(
                &[entry],
                GameKind::Myth2,
                &[],
                0,
                DataChecksums::default(),
                &[],
                None,
            );
            let game = session.room.game(7).expect("listed");
            assert_eq!(
                (
                    game.in_progress,
                    game.allows_midgame,
                    game.is_closed,
                    game.has_password
                ),
                (in_progress, midgame, closed, password),
                "flags {flags:#x}"
            );
        }
    }

    #[test]
    fn active_endpoint_falls_back_when_banner_only_plugin_has_empty_host() {
        let cfg = MetaserverConfig {
            installed_plugins: vec![MetaserverPlugin {
                name: "Banner Only".to_owned(),
                host: "   ".to_owned(),
                port: 6321,
            }],
            active_plugin: Some("banner only".to_owned()),
            default_host: "metaserver.bagrada.net".to_owned(),
            default_port: 6321,
            ..MetaserverConfig::default()
        };
        assert_eq!(
            cfg.active_endpoint(),
            ("metaserver.bagrada.net".to_owned(), 6321)
        );
    }

    #[test]
    fn room_move_to_unlisted_or_updated_room_preserves_recording_stream_flags() {
        let mut session = MetaserverSession::new(MetaserverConfig::default());
        session.update_rooms(&[RoomInfo {
            room_id: 1,
            player_count: 2,
            host_ip: 0,
            port: 6322,
            game_count: 0,
            room_type: 0,
            room_flags: 0,
            unused: [0; 4],
        }]);
        let _ = session.handle_wire_event(
            MetaserverEvent::RoomEntered {
                room_id: 1,
                user_id: 42,
                max_players_per_room: 100,
            },
            GameKind::Myth2,
            &[],
            0,
            DataChecksums::default(),
            &[],
            None,
        );
        assert!(!session.room().supports_recording_stream());

        // Move into an unlisted ranked film-streaming room (room_id = 99, flags = 3).
        let _ = session.handle_wire_event(
            MetaserverEvent::MoveRoom(RoomMoveRequest {
                target: RoomTarget {
                    room_id: 99,
                    host: "127.0.0.1".to_owned(),
                    port: 6399,
                    room_type: ROOM_TYPE_RANKED,
                    room_flags: 3,
                },
                in_seconds: 5,
                reason: b"maintenance".to_vec(),
            }),
            GameKind::Myth2,
            &[],
            0,
            DataChecksums::default(),
            &[],
            None,
        );
        let _ = session.handle_wire_event(
            MetaserverEvent::RoomEntered {
                room_id: 99,
                user_id: 42,
                max_players_per_room: 100,
            },
            GameKind::Myth2,
            &[],
            0,
            DataChecksums::default(),
            &[],
            None,
        );
        assert_eq!(session.room().active_room_id, Some(99));
        assert_eq!(session.room().active_room_type, ROOM_TYPE_RANKED);
        assert_eq!(session.room().active_room_flags, 3);
        assert!(session.room().supports_recording_stream());

        // Moving back to listed room 1 with updated flags refreshes RoomEntry in self.room.rooms.
        let _ = session.handle_wire_event(
            MetaserverEvent::MoveRoom(RoomMoveRequest {
                target: RoomTarget {
                    room_id: 1,
                    host: "127.0.0.2".to_owned(),
                    port: 6355,
                    room_type: ROOM_TYPE_TOURNAMENT,
                    room_flags: 3,
                },
                in_seconds: 0,
                reason: Vec::new(),
            }),
            GameKind::Myth2,
            &[],
            0,
            DataChecksums::default(),
            &[],
            None,
        );
        let _ = session.handle_wire_event(
            MetaserverEvent::RoomEntered {
                room_id: 1,
                user_id: 42,
                max_players_per_room: 100,
            },
            GameKind::Myth2,
            &[],
            0,
            DataChecksums::default(),
            &[],
            None,
        );
        let listed = session.room().active_room().expect("listed room 1");
        assert!(listed.is_tournament);
        assert!(listed.supports_film_stream);
        assert_eq!(listed.info.port, 6355);
        assert!(session.room().supports_recording_stream());
    }
}
