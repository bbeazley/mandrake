pub mod controller;
pub mod find_player;
pub mod password;
pub mod player_info;
pub mod progress;
pub mod room;
pub(crate) mod room_common;
pub mod server_select;
pub mod url_prompt;

use mandrake_common::FourCC;
use mandrake_session::metaserver::{
    FindPlayerModal, GamePasswordPrompt, MetaserverConnecting, MetaserverError, MetaserverRoom,
    MissingPluginsModal, PlayerInfoModal, ServerSelect, UrlPromptModal,
};
use mandrake_session::{Action, FrameInput, MetaserverAction, MetaserverScreen, SoundCue, Text};

pub use self::controller::{GenericMetaserverController, MetaserverUiStyle};
use crate::core::{DialogStack, Hit};
use crate::resources::Resources;

pub const MEDI: FourCC = FourCC(*b"medi");
pub const ALT_MDI: FourCC = FourCC(*b"!mdi");
pub const INMS: FourCC = FourCC(*b"inms");
pub const INMS_PAIR: (FourCC, FourCC) = (FourCC(*b"stli"), INMS);
pub const INAS: FourCC = FourCC(*b"inas");
pub const NEPI: FourCC = FourCC(*b"nepi");
pub const NEGI: FourCC = FourCC(*b"negi");

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MetaserverFrameOutput {
    pub actions: Vec<Action>,
    pub metaserver_actions: Vec<MetaserverAction>,
    pub sounds: Vec<SoundCue>,
    pub clicked_urls: Vec<Text>,
}

pub struct MetaserverFrame<'a> {
    pub stack: &'a mut DialogStack,
    pub res: &'a mut Resources,
    pub input: &'a FrameInput<'a>,
    pub now_tick: u64,
    pub ticks: i32,
    pub hits: &'a [Hit],
    pub host_port: u16,
    pub host_game_name: &'a Text,
    pub out: &'a mut MetaserverFrameOutput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaserverScreenKind {
    ServerSelect,
    Connecting,
    Error,
    Room,
    PasswordPrompt,
    FindPlayer,
    PlayerInfo,
    UrlPrompt,
    MissingPlugins,
}

impl MetaserverScreenKind {
    pub const fn of(screen: &MetaserverScreen<'_>) -> Self {
        match screen {
            MetaserverScreen::ServerSelect(_) => Self::ServerSelect,
            MetaserverScreen::Connecting(_) => Self::Connecting,
            MetaserverScreen::Error(_, _) => Self::Error,
            MetaserverScreen::Room(_) => Self::Room,
            MetaserverScreen::PasswordPrompt(_, _) => Self::PasswordPrompt,
            MetaserverScreen::FindPlayer(_, _) => Self::FindPlayer,
            MetaserverScreen::PlayerInfo(_, _) => Self::PlayerInfo,
            MetaserverScreen::UrlPrompt(_, _) => Self::UrlPrompt,
            MetaserverScreen::MissingPlugins(_, _) => Self::MissingPlugins,
        }
    }

    pub const fn uses_room_base(self) -> bool {
        matches!(
            self,
            Self::Room
                | Self::PasswordPrompt
                | Self::FindPlayer
                | Self::PlayerInfo
                | Self::MissingPlugins
        )
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Myth2MetaserverStyle {
    alt_layout: bool,
}

impl MetaserverUiStyle for Myth2MetaserverStyle {
    type OpenContext<'a> = ();
    type ServerSelect = server_select::ServerSelectScreen;
    type Room = room::RoomScreen;
    type Progress = progress::ProgressScreen;
    type Password = password::PasswordPromptScreen;
    type FindPlayer = find_player::FindPlayerScreen;
    type PlayerInfo = player_info::PlayerInfoScreen;
    type UrlPrompt = url_prompt::UrlPromptScreen;
    type MissingPlugins = crate::screens::plugins_missing::MissingPluginsDialog;

    fn open_server_select(
        &mut self,
        data: &ServerSelect,
        _ctx: &mut (),
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::ServerSelect> {
        server_select::ServerSelectScreen::open(data, res, stack)
    }

    fn frame_server_select(
        screen: &mut Self::ServerSelect,
        data: &ServerSelect,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame(data, frame);
    }

    fn open_room(
        &mut self,
        room: &MetaserverRoom,
        _ctx: &mut (),
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Room> {
        room::RoomScreen::open(room, self.alt_layout, res, stack)
    }

    fn sync_room_background(
        screen: &mut Self::Room,
        room: &MetaserverRoom,
        stack: &mut DialogStack,
        now_tick: u64,
    ) {
        screen.sync_background(room, stack, now_tick);
    }

    fn frame_room(screen: &mut Self::Room, room: &MetaserverRoom, frame: &mut MetaserverFrame<'_>) {
        screen.frame(room, frame);
    }

    fn open_connecting(
        &mut self,
        data: &MetaserverConnecting,
        _ctx: &mut (),
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Progress> {
        progress::ProgressScreen::open_connecting(data, res, stack)
    }

    fn open_error(
        &mut self,
        data: &MetaserverError,
        _in_room: bool,
        _ctx: &mut (),
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Progress> {
        progress::ProgressScreen::open_error(data, res, stack)
    }

    fn progress_dialog_id(_screen: &Self::Progress) -> FourCC {
        progress::PRDN
    }

    fn frame_connecting(
        screen: &mut Self::Progress,
        data: &MetaserverConnecting,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame_connecting(data, frame);
    }

    fn frame_error(
        screen: &mut Self::Progress,
        data: &MetaserverError,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame_error(data, frame);
    }

    fn open_password(
        &mut self,
        data: &GamePasswordPrompt,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Password> {
        password::PasswordPromptScreen::open(data, res, stack)
    }

    fn password_dialog_id(_screen: &Self::Password) -> FourCC {
        password::GAPD
    }

    fn frame_password(
        screen: &mut Self::Password,
        data: &GamePasswordPrompt,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame(data, frame);
    }

    fn open_find_player(
        &mut self,
        data: &FindPlayerModal,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::FindPlayer> {
        find_player::FindPlayerScreen::open(data, res, stack)
    }

    fn find_player_dialog_id(_screen: &Self::FindPlayer) -> FourCC {
        find_player::FIPL
    }

    fn frame_find_player(
        screen: &mut Self::FindPlayer,
        data: &FindPlayerModal,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame(data, frame);
    }

    fn open_player_info(
        &mut self,
        data: &PlayerInfoModal,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::PlayerInfo> {
        player_info::PlayerInfoScreen::open(data, res, stack)
    }

    fn player_info_dialog_id(_screen: &Self::PlayerInfo) -> FourCC {
        player_info::STAT
    }

    fn frame_player_info(
        screen: &mut Self::PlayerInfo,
        data: &PlayerInfoModal,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame(data, frame);
    }

    fn open_url_prompt(
        &mut self,
        data: &UrlPromptModal,
        _in_room: bool,
        _ctx: &mut (),
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::UrlPrompt> {
        url_prompt::UrlPromptScreen::open(data, res, stack)
    }

    fn url_prompt_dialog_id(_screen: &Self::UrlPrompt) -> FourCC {
        url_prompt::MEUD
    }

    fn frame_url_prompt(
        screen: &mut Self::UrlPrompt,
        data: &UrlPromptModal,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame(data, frame);
    }

    fn open_missing_plugins(
        &mut self,
        data: &MissingPluginsModal,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::MissingPlugins> {
        crate::screens::plugins_missing::MissingPluginsDialog::open(&data.plugins, res, stack)
    }

    fn missing_plugins_dialog_id(_screen: &Self::MissingPlugins) -> FourCC {
        crate::screens::plugins_missing::SRSW
    }

    fn frame_missing_plugins(
        screen: &mut Self::MissingPlugins,
        data: &MissingPluginsModal,
        frame: &mut MetaserverFrame<'_>,
    ) {
        use crate::screens::plugins_missing::MissingPluginDialogEvent;
        for event in screen.sync_and_poll(&data.plugins, frame.stack, frame.hits) {
            match event {
                MissingPluginDialogEvent::Ok => frame
                    .out
                    .metaserver_actions
                    .push(MetaserverAction::DismissMissingPlugins),
                MissingPluginDialogEvent::Reload => frame
                    .out
                    .metaserver_actions
                    .push(MetaserverAction::ReloadMissingPlugins),
                MissingPluginDialogEvent::Download => frame
                    .out
                    .metaserver_actions
                    .push(MetaserverAction::DownloadMissingPlugins),
                MissingPluginDialogEvent::OpenUrl(url) => frame
                    .out
                    .metaserver_actions
                    .push(MetaserverAction::OpenMissingPluginUrl(url)),
            }
        }
    }
}

pub type MetaserverController = GenericMetaserverController<Myth2MetaserverStyle>;

impl MetaserverController {
    pub const fn new() -> Self {
        Self::with_style(Myth2MetaserverStyle { alt_layout: false })
    }

    pub fn set_alt_layout(&mut self, alt_layout: bool) {
        self.style_mut().alt_layout = alt_layout;
    }
}

pub fn format_profile_url(template: &[u8], player_id: u32) -> Option<Vec<u8>> {
    if template.is_empty() {
        return None;
    }
    let id_str = player_id.to_string();
    if let Some(pos) = template.windows(2).position(|w| w == b"%d") {
        let mut out = Vec::with_capacity(template.len() + id_str.len());
        out.extend_from_slice(&template[..pos]);
        out.extend_from_slice(id_str.as_bytes());
        out.extend_from_slice(&template[pos + 2..]);
        Some(out)
    } else {
        Some(template.to_vec())
    }
}

pub fn normalize_url(raw: &[u8]) -> Vec<u8> {
    let trimmed = raw
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map_or(&[][..], |start| {
            let end = raw
                .iter()
                .rposition(|b| !b.is_ascii_whitespace())
                .map_or(start, |e| e + 1);
            &raw[start..end]
        });
    if trimmed.starts_with(b"http://") || trimmed.starts_with(b"https://") {
        trimmed.to_vec()
    } else {
        let mut out = b"https://".to_vec();
        out.extend_from_slice(trimmed);
        out
    }
}
