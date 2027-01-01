use std::collections::{BTreeSet, VecDeque};

use mandrake_net::game_description::{GameDescription, Plugin};
use mandrake_net::game_kind::GameKind;
use mandrake_net::metaserver::wire::{BuddyEntry, OrderMember, PlayerInfoReply, RoomInfo};
use mandrake_net::player_data::until_nul;

use crate::net::{other_game_text, tfl_data_text};
use crate::text::Text;

pub(super) const ROOM_CHAT_CAPACITY: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerPluginEntry {
    pub label: String,
    pub plugin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSelect {
    pub entries: Vec<ServerPluginEntry>,
    pub selected: usize,
    pub active_plugin: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectStage {
    Login,
    Authenticating,
    EnteringRoom { room_id: i16 },
    SwitchingRoom { room_id: i16 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaserverConnecting {
    pub stage: ConnectStage,
    pub message: Text,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorReturn {
    NetPlayer,
    MainMenu,
    Room,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaserverError {
    pub message: Text,
    pub code: Option<u32>,
    pub return_to: ErrorReturn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RoomTab {
    #[default]
    Players,
    Buddies,
    Order,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomEntry {
    pub info: RoomInfo,
    pub name: Text,
    pub is_ranked: bool,
    pub is_tournament: bool,
    pub supports_film_stream: bool,
    pub is_full: bool,
    pub is_locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomPlayer {
    pub player_id: u32,
    pub room_id: i32,
    pub name: Text,
    pub team_name: Text,
    pub icon_index: u8,
    pub caste_index: u8,
    pub rank_icon: i16,
    pub ranking: i32,
    pub order_id: u16,
    pub flags: u16,
    pub colors: [u16; 8],
    pub in_game: bool,
    pub is_admin: bool,
    pub is_guest: bool,
    pub is_buddy: bool,
    pub is_gagged: bool,
    pub version: u16,
    pub build: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameIncompatibility {
    OtherGame(GameKind),
    VersionMismatch(Text),
    FoundationChecksumMismatch { expected: u32, actual: u32 },
    MissingPlugins(Vec<Plugin>),
    TflPluginMismatch { host: u32, ours: u32 },
}

impl GameIncompatibility {
    pub fn message(&self) -> Text {
        match self {
            GameIncompatibility::OtherGame(kind) => other_game_text(*kind),
            GameIncompatibility::VersionMismatch(text) => text.clone(),
            GameIncompatibility::FoundationChecksumMismatch { expected, actual } => Text(
                format!(
                    "Foundation tagset checksum mismatch (expected {expected:08x}, host {actual:08x})."
                )
                .into_bytes(),
            ),
            GameIncompatibility::MissingPlugins(missing) => {
                let mut out = b"Missing required plugins: ".to_vec();
                for (i, plugin) in missing.iter().enumerate() {
                    if i > 0 {
                        out.extend_from_slice(b", ");
                    }
                    out.extend_from_slice(until_nul(&plugin.name));
                }
                Text(out)
            }
            GameIncompatibility::TflPluginMismatch { host, ours } => {
                tfl_data_text(mandrake_net::tfl::DataMismatch::Plugin {
                    host: *host,
                    ours: *ours,
                })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomGame {
    pub game_id: u32,
    pub creating_player_id: u32,
    pub host_ip: u32,
    pub host_address: String,
    pub port: u16,
    pub scoring: u8,
    pub seconds_remaining: i32,
    pub room_id: i16,
    pub description: GameDescription,
    pub has_password: bool,
    pub in_progress: bool,
    pub allows_midgame: bool,
    pub is_closed: bool,
    pub incompatible: Option<GameIncompatibility>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum MetaserverStartupAction {
    EnterRoomOnly,
    JoinGame {
        host_user_id: Option<u32>,
        game_name: Option<Text>,
    },
    HostGame {
        name: Text,
        password: Text,
        port: u16,
        autohost: bool,
    },
}

impl std::fmt::Debug for MetaserverStartupAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EnterRoomOnly => f.write_str("EnterRoomOnly"),
            Self::JoinGame {
                host_user_id,
                game_name,
            } => f
                .debug_struct("JoinGame")
                .field("host_user_id", host_user_id)
                .field("game_name", game_name)
                .finish(),
            Self::HostGame {
                name,
                password: _,
                port,
                autohost,
            } => f
                .debug_struct("HostGame")
                .field("name", name)
                .field("password", &"<REDACTED>")
                .field("port", port)
                .field("autohost", autohost)
                .finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaserverStartupTarget {
    pub room_id: Option<i16>,
    pub action: MetaserverStartupAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomChatKind {
    Chat,
    WhisperFrom,
    WhisperTo,
    ServerNotice,
    Motd,
    LocalCommand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomChatLine {
    pub kind: RoomChatKind,
    pub sender_id: Option<u32>,
    pub sender_name: Text,
    pub color: [u16; 4],
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPlayerResult {
    pub player_id: u32,
    pub room_id: i16,
    pub room_name: Text,
    pub name: Text,
    pub team_name: Text,
    pub rank_icon: i16,
    pub order_id: u16,
    pub flags: u16,
    pub in_game: bool,
    pub colors: [u16; 8],
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetaserverRoom {
    pub user_id: u32,
    pub order_id: u16,
    pub is_guest: bool,
    pub connected: bool,
    pub active_room_id: Option<i16>,
    pub pending_room_id: Option<i16>,
    pub active_room_type: i16,
    pub active_room_flags: u16,
    pub max_players_per_room: u16,
    pub rooms: Vec<RoomEntry>,
    pub rooms_rev: u64,
    pub players: Vec<RoomPlayer>,
    pub players_rev: u64,
    pub selected_player: Option<u32>,
    pub games: Vec<RoomGame>,
    pub games_rev: u64,
    pub selected_game: Option<u32>,
    pub chat: VecDeque<RoomChatLine>,
    pub chat_seq: u64,
    pub chat_clear_rev: u64,
    pub motd: Option<Text>,
    pub active_tab: RoomTab,
    pub buddies_tab_enabled: bool,
    pub order_tab_enabled: bool,
    pub buddies: Vec<BuddyEntry>,
    pub buddy_results: Vec<SearchPlayerResult>,
    pub buddies_rev: u64,
    pub order_members: Vec<OrderMember>,
    pub order_results: Vec<SearchPlayerResult>,
    pub order_rev: u64,
    pub gagged_players: BTreeSet<u32>,
    pub autohost_armed: bool,
    pub auto_fetch_plugins: bool,
}

impl MetaserverRoom {
    pub fn active_room(&self) -> Option<&RoomEntry> {
        let id = self.active_room_id?;
        self.rooms.iter().find(|r| r.info.room_id == id)
    }

    pub const fn display_room_id(&self) -> Option<i16> {
        match self.pending_room_id {
            Some(id) => Some(id),
            None => self.active_room_id,
        }
    }

    pub fn supports_recording_stream(&self) -> bool {
        self.active_room()
            .map_or((self.active_room_flags & 3) == 3, |r| {
                r.supports_film_stream
            })
    }

    pub fn player(&self, player_id: u32) -> Option<&RoomPlayer> {
        self.players.iter().find(|p| p.player_id == player_id)
    }

    pub fn game(&self, game_id: u32) -> Option<&RoomGame> {
        self.games.iter().find(|g| g.game_id == game_id)
    }

    pub fn is_buddy(&self, player_id: u32) -> bool {
        player_id != 0 && self.buddies.iter().any(|b| b.player_id == player_id)
    }

    pub fn is_gagged(&self, player_id: u32) -> bool {
        self.gagged_players.contains(&player_id)
    }

    pub fn push_chat(&mut self, line: RoomChatLine) {
        if self.chat.len() >= ROOM_CHAT_CAPACITY {
            self.chat.pop_front();
        }
        self.chat.push_back(line);
        self.chat_seq = self.chat_seq.wrapping_add(1);
    }

    pub fn clear_chat(&mut self) {
        self.chat.clear();
        self.chat_clear_rev = self.chat_clear_rev.wrapping_add(1);
    }

    pub(super) fn refresh_player_flags(&mut self) {
        let buddies = &self.buddies;
        let gagged = &self.gagged_players;
        for player in &mut self.players {
            player.is_buddy = buddies.iter().any(|b| b.player_id == player.player_id);
            player.is_gagged = gagged.contains(&player.player_id);
        }
        self.players_rev = self.players_rev.wrapping_add(1);
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct GamePasswordPrompt {
    pub game_id: u32,
    pub game_name: Text,
    pub host_address: String,
    pub port: u16,
    pub target_room_id: i16,
    pub password: Text,
}

impl std::fmt::Debug for GamePasswordPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GamePasswordPrompt")
            .field("game_id", &self.game_id)
            .field("game_name", &self.game_name)
            .field("host_address", &self.host_address)
            .field("port", &self.port)
            .field("target_room_id", &self.target_room_id)
            .field("password", &"<REDACTED>")
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindPlayerModal {
    pub query: Text,
    pub searching: bool,
    pub results: Vec<SearchPlayerResult>,
    pub selected: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerInfoModal {
    pub player_id: u32,
    pub is_self: bool,
    pub loading: bool,
    pub info: Option<Box<PlayerInfoReply>>,
    pub show_order_scores: bool,
    pub selected_category: usize,
    pub city: Text,
    pub state: Text,
    pub country: Text,
    pub quote: Text,
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlPromptModal {
    pub message: Text,
    pub url: Text,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingPluginsModal {
    pub game_id: u32,
    pub plugins: Vec<Plugin>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MetaserverScreen<'a> {
    ServerSelect(&'a ServerSelect),
    Connecting(&'a MetaserverConnecting),
    Error(Option<&'a MetaserverRoom>, &'a MetaserverError),
    Room(&'a MetaserverRoom),
    PasswordPrompt(&'a MetaserverRoom, &'a GamePasswordPrompt),
    FindPlayer(&'a MetaserverRoom, &'a FindPlayerModal),
    PlayerInfo(&'a MetaserverRoom, &'a PlayerInfoModal),
    UrlPrompt(Option<&'a MetaserverRoom>, &'a UrlPromptModal),
    MissingPlugins(&'a MetaserverRoom, &'a MissingPluginsModal),
}
