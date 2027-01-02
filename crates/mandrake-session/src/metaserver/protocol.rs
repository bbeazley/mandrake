use std::collections::BTreeMap;

use mandrake_net::game_kind::GameKind;
use mandrake_net::metaserver::client::{LoginConfig, MetaserverEvent};
use mandrake_net::metaserver::wire::{
    ChatPacket, GamePlayerTeams, GameScorePacket, HostProxyConnect, MetaserverGameBlob,
};

use super::RoomTarget;
use super::config::{MetaserverPlugin, MetaserverSettings};
use super::types::{
    FindPlayerModal, GamePasswordPrompt, MetaserverConnecting, MetaserverError,
    MissingPluginsModal, PlayerInfoModal, RoomTab, ServerSelect, UrlPromptModal,
};
use crate::text::Text;

#[derive(Clone, PartialEq, Eq)]
pub enum MetaserverAction {
    OpenServerSelect,
    SelectServer(usize),
    ConfirmServerSelect,
    SetHostOverride(Option<String>),
    UpdateLogin {
        login: Text,
        password: Option<Text>,
        save_password: bool,
        update_appearance: bool,
    },
    Connect {
        login: Text,
        password: Text,
        guest: bool,
        save_password: bool,
        update_appearance: bool,
    },
    ConnectTransient {
        login: Text,
        password: Text,
        guest: bool,
        update_appearance: bool,
    },
    Cancel,
    DismissError,
    Disconnect,
    SwitchRoom(i16),
    SelectPlayer(Option<u32>),
    SelectGame(Option<u32>),
    SelectTab(RoomTab),
    RefreshTab {
        now_ms: u64,
    },
    SendChat(Text),
    SendWhisper {
        target_id: u32,
        text: Text,
    },
    ToggleGag(u32),
    AddBuddy(u32),
    RemoveBuddy(u32),
    HostGame {
        name: Text,
        password: Text,
        port: u16,
        autohost: bool,
    },
    JoinSelectedGame,
    JoinGame(u32),
    SubmitGamePassword(Text),
    OpenFindPlayer,
    SearchPlayers(Text),
    SelectSearchResult(Option<usize>),
    GoToPlayer {
        player_id: u32,
        room_id: i16,
    },
    OpenPlayerInfo(u32),
    ToggleOrderScores,
    SelectScoreCategory(usize),
    EditProfile {
        city: Text,
        state: Text,
        country: Text,
        quote: Text,
    },
    SaveProfile,
    ConfirmUrl,
    DeclineUrl,
    DismissMissingPlugins,
    DownloadMissingPlugins,
    ReloadMissingPlugins,
    OpenMissingPluginUrl(Text),
    Tick {
        now_ms: u64,
    },
}

impl std::fmt::Debug for MetaserverAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OpenServerSelect => f.write_str("OpenServerSelect"),
            Self::SelectServer(index) => f.debug_tuple("SelectServer").field(index).finish(),
            Self::ConfirmServerSelect => f.write_str("ConfirmServerSelect"),
            Self::SetHostOverride(host) => f.debug_tuple("SetHostOverride").field(host).finish(),
            Self::UpdateLogin {
                login,
                password: _,
                save_password,
                update_appearance,
            } => f
                .debug_struct("UpdateLogin")
                .field("login", login)
                .field("password", &"<REDACTED>")
                .field("save_password", save_password)
                .field("update_appearance", update_appearance)
                .finish(),
            Self::Connect {
                login,
                password: _,
                guest,
                save_password,
                update_appearance,
            } => f
                .debug_struct("Connect")
                .field("login", login)
                .field("password", &"<REDACTED>")
                .field("guest", guest)
                .field("save_password", save_password)
                .field("update_appearance", update_appearance)
                .finish(),
            Self::ConnectTransient {
                login,
                password: _,
                guest,
                update_appearance,
            } => f
                .debug_struct("ConnectTransient")
                .field("login", login)
                .field("password", &"<REDACTED>")
                .field("guest", guest)
                .field("update_appearance", update_appearance)
                .finish(),
            Self::Cancel => f.write_str("Cancel"),
            Self::DismissError => f.write_str("DismissError"),
            Self::Disconnect => f.write_str("Disconnect"),
            Self::SwitchRoom(room_id) => f.debug_tuple("SwitchRoom").field(room_id).finish(),
            Self::SelectPlayer(player_id) => {
                f.debug_tuple("SelectPlayer").field(player_id).finish()
            }
            Self::SelectGame(game_id) => f.debug_tuple("SelectGame").field(game_id).finish(),
            Self::SelectTab(tab) => f.debug_tuple("SelectTab").field(tab).finish(),
            Self::RefreshTab { now_ms } => f
                .debug_struct("RefreshTab")
                .field("now_ms", now_ms)
                .finish(),
            Self::SendChat(text) => f.debug_tuple("SendChat").field(text).finish(),
            Self::SendWhisper { target_id, text } => f
                .debug_struct("SendWhisper")
                .field("target_id", target_id)
                .field("text", text)
                .finish(),
            Self::ToggleGag(player_id) => f.debug_tuple("ToggleGag").field(player_id).finish(),
            Self::AddBuddy(player_id) => f.debug_tuple("AddBuddy").field(player_id).finish(),
            Self::RemoveBuddy(player_id) => f.debug_tuple("RemoveBuddy").field(player_id).finish(),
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
            Self::JoinSelectedGame => f.write_str("JoinSelectedGame"),
            Self::JoinGame(game_id) => f.debug_tuple("JoinGame").field(game_id).finish(),
            Self::SubmitGamePassword(_) => f
                .debug_tuple("SubmitGamePassword")
                .field(&"<REDACTED>")
                .finish(),
            Self::OpenFindPlayer => f.write_str("OpenFindPlayer"),
            Self::SearchPlayers(query) => f.debug_tuple("SearchPlayers").field(query).finish(),
            Self::SelectSearchResult(index) => {
                f.debug_tuple("SelectSearchResult").field(index).finish()
            }
            Self::GoToPlayer { player_id, room_id } => f
                .debug_struct("GoToPlayer")
                .field("player_id", player_id)
                .field("room_id", room_id)
                .finish(),
            Self::OpenPlayerInfo(player_id) => {
                f.debug_tuple("OpenPlayerInfo").field(player_id).finish()
            }
            Self::ToggleOrderScores => f.write_str("ToggleOrderScores"),
            Self::SelectScoreCategory(cat) => {
                f.debug_tuple("SelectScoreCategory").field(cat).finish()
            }
            Self::EditProfile {
                city,
                state,
                country,
                quote,
            } => f
                .debug_struct("EditProfile")
                .field("city", city)
                .field("state", state)
                .field("country", country)
                .field("quote", quote)
                .finish(),
            Self::SaveProfile => f.write_str("SaveProfile"),
            Self::ConfirmUrl => f.write_str("ConfirmUrl"),
            Self::DeclineUrl => f.write_str("DeclineUrl"),
            Self::DismissMissingPlugins => f.write_str("DismissMissingPlugins"),
            Self::DownloadMissingPlugins => f.write_str("DownloadMissingPlugins"),
            Self::ReloadMissingPlugins => f.write_str("ReloadMissingPlugins"),
            Self::OpenMissingPluginUrl(url) => {
                f.debug_tuple("OpenMissingPluginUrl").field(url).finish()
            }
            Self::Tick { now_ms } => f.debug_struct("Tick").field("now_ms", now_ms).finish(),
        }
    }
}

struct RedactedLoginConfig<'a>(&'a LoginConfig);

impl std::fmt::Debug for RedactedLoginConfig<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let cfg = self.0;
        f.debug_struct("LoginConfig")
            .field("login_host", &cfg.login_host)
            .field("login_port", &cfg.login_port)
            .field("login", &cfg.login)
            .field("password", &"<REDACTED>")
            .field("guest", &cfg.guest)
            .field("update_appearance", &cfg.update_appearance)
            .field("player_data", &cfg.player_data)
            .field("language", &cfg.language)
            .field("game_kind", &cfg.game_kind)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum MetaserverRequest {
    SwitchPlugin(Option<String>),
    SaveSettings(MetaserverSettings),
    ConnectLogin {
        host: String,
        port: u16,
        config: LoginConfig,
    },
    ConnectRoom(RoomTarget),
    SendChangeRoom(i16),
    Disconnect,
    SendRoomChat(ChatPacket),
    SendWhisper {
        target_id: u32,
        chat: ChatPacket,
    },
    QueryBuddies,
    QueryOrder,
    UpdateBuddy {
        player_id: u32,
        add: bool,
    },
    SearchPlayers(Text),
    QueryPlayerInfo(u32),
    UpdatePlayerInfo {
        city: Text,
        state: Text,
        country: Text,
        quote: Text,
    },
    OpenUrl(Text),
    SetInGame(bool),
    SetPlayerMode(u16),
    RequestFullUpdate,
    SyncGameAdd {
        port: u16,
        order_index: u16,
        blob: Box<MetaserverGameBlob>,
    },
    SyncGameUpdate {
        port: u16,
        order_index: u16,
        blob: Box<MetaserverGameBlob>,
    },
    SyncGameRemove,
    ConfigureGameTransport {
        on_metaserver: bool,
        use_greeting: bool,
        autohost: bool,
    },
    HostProxyConnect(HostProxyConnect),
    ResetScoring,
    SendGamePlayerList {
        game_id: u32,
        player_ids: Vec<u32>,
    },
    SendGamePlayerTeams(GamePlayerTeams),
    SendStartGame {
        game_id: u32,
        time_limit_secs: i32,
    },
    SendGameScore(Box<GameScorePacket>),
    SetRecordingStream(bool),
    SendRecordingHeader(Vec<u8>),
    SendRecordingCommand(Vec<u8>),
    SendRecordingEnd {
        final_tick: u32,
    },
}

impl std::fmt::Debug for MetaserverRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SwitchPlugin(plugin) => f.debug_tuple("SwitchPlugin").field(plugin).finish(),
            Self::SaveSettings(settings) => f.debug_tuple("SaveSettings").field(settings).finish(),
            Self::ConnectLogin { host, port, config } => f
                .debug_struct("ConnectLogin")
                .field("host", host)
                .field("port", port)
                .field("config", &RedactedLoginConfig(config))
                .finish(),
            Self::ConnectRoom(target) => f.debug_tuple("ConnectRoom").field(target).finish(),
            Self::SendChangeRoom(room_id) => {
                f.debug_tuple("SendChangeRoom").field(room_id).finish()
            }
            Self::Disconnect => f.write_str("Disconnect"),
            Self::SendRoomChat(chat) => f.debug_tuple("SendRoomChat").field(chat).finish(),
            Self::SendWhisper { target_id, chat } => f
                .debug_struct("SendWhisper")
                .field("target_id", target_id)
                .field("chat", chat)
                .finish(),
            Self::QueryBuddies => f.write_str("QueryBuddies"),
            Self::QueryOrder => f.write_str("QueryOrder"),
            Self::UpdateBuddy { player_id, add } => f
                .debug_struct("UpdateBuddy")
                .field("player_id", player_id)
                .field("add", add)
                .finish(),
            Self::SearchPlayers(query) => f.debug_tuple("SearchPlayers").field(query).finish(),
            Self::QueryPlayerInfo(player_id) => {
                f.debug_tuple("QueryPlayerInfo").field(player_id).finish()
            }
            Self::UpdatePlayerInfo {
                city,
                state,
                country,
                quote,
            } => f
                .debug_struct("UpdatePlayerInfo")
                .field("city", city)
                .field("state", state)
                .field("country", country)
                .field("quote", quote)
                .finish(),
            Self::OpenUrl(url) => f.debug_tuple("OpenUrl").field(url).finish(),
            Self::SetInGame(in_game) => f.debug_tuple("SetInGame").field(in_game).finish(),
            Self::SetPlayerMode(mode) => f.debug_tuple("SetPlayerMode").field(mode).finish(),
            Self::RequestFullUpdate => f.write_str("RequestFullUpdate"),
            Self::SyncGameAdd {
                port,
                order_index,
                blob,
            } => f
                .debug_struct("SyncGameAdd")
                .field("port", port)
                .field("order_index", order_index)
                .field("blob", blob)
                .finish(),
            Self::SyncGameUpdate {
                port,
                order_index,
                blob,
            } => f
                .debug_struct("SyncGameUpdate")
                .field("port", port)
                .field("order_index", order_index)
                .field("blob", blob)
                .finish(),
            Self::SyncGameRemove => f.write_str("SyncGameRemove"),
            Self::ConfigureGameTransport {
                on_metaserver,
                use_greeting,
                autohost,
            } => f
                .debug_struct("ConfigureGameTransport")
                .field("on_metaserver", on_metaserver)
                .field("use_greeting", use_greeting)
                .field("autohost", autohost)
                .finish(),
            Self::HostProxyConnect(proxy) => {
                f.debug_tuple("HostProxyConnect").field(proxy).finish()
            }
            Self::ResetScoring => f.write_str("ResetScoring"),
            Self::SendGamePlayerList {
                game_id,
                player_ids,
            } => f
                .debug_struct("SendGamePlayerList")
                .field("game_id", game_id)
                .field("player_ids", player_ids)
                .finish(),
            Self::SendGamePlayerTeams(teams) => {
                f.debug_tuple("SendGamePlayerTeams").field(teams).finish()
            }
            Self::SendStartGame {
                game_id,
                time_limit_secs,
            } => f
                .debug_struct("SendStartGame")
                .field("game_id", game_id)
                .field("time_limit_secs", time_limit_secs)
                .finish(),
            Self::SendGameScore(score) => f.debug_tuple("SendGameScore").field(score).finish(),
            Self::SetRecordingStream(enabled) => {
                f.debug_tuple("SetRecordingStream").field(enabled).finish()
            }
            Self::SendRecordingHeader(bytes) => {
                f.debug_tuple("SendRecordingHeader").field(bytes).finish()
            }
            Self::SendRecordingCommand(bytes) => {
                f.debug_tuple("SendRecordingCommand").field(bytes).finish()
            }
            Self::SendRecordingEnd { final_tick } => f
                .debug_struct("SendRecordingEnd")
                .field("final_tick", final_tick)
                .finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaserverSessionEvent {
    Wire(MetaserverEvent),
    TransportError {
        message: Text,
        fatal: bool,
    },
    PluginReloaded {
        active_plugin: Option<String>,
        installed_plugins: Vec<MetaserverPlugin>,
        room_names: BTreeMap<i16, Text>,
    },
    GameScoringReport(Box<GameScorePacket>),
    GamePlayerTeamsReady(GamePlayerTeams),
    RecordingHeaderChunk(Vec<u8>),
    RecordingCommandChunk(Vec<u8>),
    RecordingEnded {
        final_tick: u32,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct MetaserverGameContext {
    pub is_host: bool,
    pub game_kind: GameKind,
    pub game_id: u32,
    pub port: u16,
    pub room_id: i16,
    pub autohost: bool,
    pub game_advertised: bool,
    pub in_progress: bool,
    pub recording_stream_allowed: bool,
    pub recording_stream_active: bool,
}

#[derive(Clone)]
pub(crate) struct PendingMetaserverJoin {
    pub game_id: u32,
    pub host_address: String,
    pub port: u16,
    pub password: Text,
    pub target_room_id: i16,
}

impl std::fmt::Debug for PendingMetaserverJoin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingMetaserverJoin")
            .field("game_id", &self.game_id)
            .field("host_address", &self.host_address)
            .field("port", &self.port)
            .field("password", &"<REDACTED>")
            .field("target_room_id", &self.target_room_id)
            .finish()
    }
}

#[derive(Debug)]
pub(super) enum MetaserverUi {
    Hidden,
    ServerSelect(ServerSelect),
    Connecting(MetaserverConnecting),
    Error(MetaserverError),
    Room,
    PasswordPrompt(GamePasswordPrompt),
    FindPlayer(FindPlayerModal),
    PlayerInfo(PlayerInfoModal),
    UrlPrompt(UrlPromptModal),
    MissingPlugins(MissingPluginsModal),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum SessionBridge {
    None,
    ReturnToNetPlayer,
    ReturnToMainMenu,
    LaunchHost {
        name: Text,
        password: Text,
        port: u16,
        room_id: i16,
        autohost: bool,
    },
    LaunchJoin {
        address: Text,
        password: Text,
    },
    NotifyLobbyDisconnected,
    ReloadPlugins,
    ResolveMissingPlugins {
        source: crate::plugin_fetch::PluginFetchSource,
        plugins: Vec<crate::plugin_fetch::MissingPluginSpec>,
    },
}

impl std::fmt::Debug for SessionBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::ReturnToNetPlayer => f.write_str("ReturnToNetPlayer"),
            Self::ReturnToMainMenu => f.write_str("ReturnToMainMenu"),
            Self::LaunchHost {
                name,
                password: _,
                port,
                room_id,
                autohost,
            } => f
                .debug_struct("LaunchHost")
                .field("name", name)
                .field("password", &"<REDACTED>")
                .field("port", port)
                .field("room_id", room_id)
                .field("autohost", autohost)
                .finish(),
            Self::LaunchJoin {
                address,
                password: _,
            } => f
                .debug_struct("LaunchJoin")
                .field("address", address)
                .field("password", &"<REDACTED>")
                .finish(),
            Self::NotifyLobbyDisconnected => f.write_str("NotifyLobbyDisconnected"),
            Self::ReloadPlugins => f.write_str("ReloadPlugins"),
            Self::ResolveMissingPlugins { source, plugins } => f
                .debug_struct("ResolveMissingPlugins")
                .field("source", source)
                .field("plugins", plugins)
                .finish(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct MetaserverCompatContext<'a> {
    pub game_kind: GameKind,
    pub installed_plugins: &'a [mandrake_net::game_description::Plugin],
    pub foundation_checksum: u32,
    pub tfl_data: crate::net::DataChecksums,
    pub tfl_external_plugins: &'a [crate::net::TflExternalPlugin],
    pub hosted_game_name: Option<&'a [u8]>,
}
