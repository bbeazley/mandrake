mod modals;
mod room;

use mandrake_common::FourCC;
use mandrake_session::metaserver::{
    FindPlayerModal, GamePasswordPrompt, MetaserverConnecting, MetaserverError, MetaserverRoom,
    PlayerInfoModal, UrlPromptModal,
};

use self::modals::{
    M3PasswordModal, M3ProgressModal, M3UrlPromptModal, open_m3_find_player, open_m3_player_info,
};
pub use self::room::M3RoomScreen;
use crate::core::DialogStack;
use crate::resources::Resources;
use crate::screens::metaserver::{
    GenericMetaserverController, MetaserverFrame, MetaserverUiStyle, find_player, player_info,
};

pub const NEMA: FourCC = FourCC(*b"nema");
pub const PLLI: FourCC = FourCC(*b"plli");
pub const PBLI: FourCC = FourCC(*b"pbli");
pub const POLI: FourCC = FourCC(*b"poli");
pub const ROTA: FourCC = FourCC(*b"rota");
pub const BUTA: FourCC = FourCC(*b"buta");
pub const ORTA: FourCC = FourCC(*b"orta");
pub const LOTA: FourCC = FourCC(*b"lota");
pub const NATA: FourCC = FourCC(*b"nata");
pub const ROLI: FourCC = FourCC(*b"roli");
pub const GALI: FourCC = FourCC(*b"gali");
pub const GEID: FourCC = FourCC(*b"geid");

pub(super) const BG_ART: FourCC = FourCC(*b"JBG1");
pub(super) const STANDALONE_BG_ART: FourCC = FourCC(*b"inmu");
pub(super) const JTAB_ART: FourCC = FourCC(*b"JTab");
pub(super) const INNN: FourCC = FourCC(*b"innn");
pub(super) const GEID_BG_PRIMARY: FourCC = FourCC(*b"IYes");
pub(super) const GEID_BG_FALLBACK: FourCC = FourCC(*b"IOKx");
pub(super) const GEID_CANCEL_ART: FourCC = FourCC(*b"IYB1");
pub(super) const GEID_OK_ART: FourCC = FourCC(*b"IYB2");
pub(super) const GEID_BTN_FALLBACK: FourCC = FourCC(*b"IOKB");

pub const NEMA_CHAT_EDIT: i16 = 2;
pub const NEMA_LEAVE: i16 = 3;
pub const NEMA_SEND: i16 = 4;
pub const NEMA_MUTE: i16 = 5;
pub const NEMA_STATS: i16 = 6;
pub const NEMA_FIND: i16 = 7;
pub const NEMA_BUDDY: i16 = 8;
pub const NEMA_HOST_GAME: i16 = 9;
pub const NEMA_ENTER_OR_JOIN: i16 = 10;
pub const NEMA_SAVE_FILM: i16 = 11;
pub const NEMA_CHAT_LOG: i16 = 444;

pub const PLLI_LIST: i16 = 555;
pub const PBLI_LIST: i16 = 556;
pub const POLI_LIST: i16 = 557;
pub(super) const LIST_HEADER: i16 = 1001;

pub const ROTA_TAB: i16 = 1000;
pub const BUTA_TAB: i16 = 2000;
pub const ORTA_TAB: i16 = 3000;
pub const LOTA_TAB: i16 = 4000;
pub const NATA_TAB: i16 = 5000;

pub const ROLI_LIST: i16 = 777;
pub const GALI_LIST: i16 = 888;

pub const GEID_CANCEL: i16 = 1;
pub const GEID_OK: i16 = 2;
pub const GEID_TITLE: i16 = 3;
pub const GEID_MESSAGE: i16 = 4;
pub const GEID_EDIT: i16 = 5;

pub(super) const JTAB_LONG_SEQ: i32 = 0;
pub(super) const JTAB_SHORT_SEQ: i32 = 3;
pub(super) const JTAB_TAB_LONG_UP: i32 = 12;
pub(super) const JTAB_TAB_LONG_DOWN: i32 = 13;
pub(super) const JTAB_TAB_UP: i32 = 15;
pub(super) const JTAB_TAB_DOWN: i32 = 16;

pub(super) const STRING_CONNECTING: usize = 0;
pub(super) const STRING_MUTE: usize = 9;
pub(super) const STRING_UNMUTE: usize = 10;
pub(super) const STRING_TAB_ROOM: usize = 19;
pub(super) const STRING_TAB_BUDDY: usize = 20;
pub(super) const STRING_NOT_BUDDY: usize = 21;
pub(super) const STRING_TAB_ORDER: usize = 22;

pub(super) const CHAT_MAX: usize = 255;
pub(super) const PASSWORD_MAX: usize = 31;

#[derive(Debug, Default, Clone, Copy)]
pub struct M3MetaserverStyle;

impl MetaserverUiStyle for M3MetaserverStyle {
    type OpenContext<'a> = ();
    type ServerSelect = ();
    type Room = M3RoomScreen;
    type Progress = M3ProgressModal;
    type Password = M3PasswordModal;
    type FindPlayer = find_player::FindPlayerScreen;
    type PlayerInfo = player_info::PlayerInfoScreen;
    type UrlPrompt = M3UrlPromptModal;
    type MissingPlugins = ();

    fn open_room(
        &mut self,
        room: &MetaserverRoom,
        _ctx: &mut (),
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Room> {
        M3RoomScreen::open(room, res, stack)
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
        M3ProgressModal::open_connecting(data, res, stack)
    }

    fn open_error(
        &mut self,
        data: &MetaserverError,
        _in_room: bool,
        _ctx: &mut (),
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Progress> {
        M3ProgressModal::open_error(data, res, stack)
    }

    fn progress_dialog_id(screen: &Self::Progress) -> FourCC {
        screen.dialog_id()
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
        M3PasswordModal::open(data, res, stack)
    }

    fn password_dialog_id(_screen: &Self::Password) -> FourCC {
        GEID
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
        open_m3_find_player(data, res, stack)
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
        open_m3_player_info(data, res, stack)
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
        M3UrlPromptModal::open(data, res, stack)
    }

    fn url_prompt_dialog_id(screen: &Self::UrlPrompt) -> FourCC {
        screen.dialog_id()
    }

    fn frame_url_prompt(
        screen: &mut Self::UrlPrompt,
        data: &UrlPromptModal,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame(data, frame);
    }
}

pub type M3MetaserverController = GenericMetaserverController<M3MetaserverStyle>;

impl M3MetaserverController {
    pub const fn new() -> Self {
        Self::with_style(M3MetaserverStyle)
    }
}
