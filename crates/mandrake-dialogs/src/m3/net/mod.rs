mod modals;
mod panels;
mod setup;
mod widgets;

use mandrake_common::FourCC;
use mandrake_session::MetaserverSettings;
use mandrake_session::net::{DEFAULT_PORT, NetPlayer, NetScreen};
use mandrake_tag::font::RgbColor;

use self::modals::{JoinModalState, open_direct_joining, open_end_barrier, open_notice};
use self::panels::{NetTab, SharedNetArt, build_game, build_lann, build_toba, read_appearance};
use self::setup::NetSetupScreen;
pub(crate) use self::widgets::{
    open_okdi, open_progress_modal, style_m3_button_seq, style_m3_edit, update_progress_modal,
};
use crate::core::{DialogStack, dialog_flags};
use crate::m3::{DIBA, PARCHMENT_SELECT_BG, TEXT_COLOR, open_panel};
use crate::resources::Resources;
use crate::screens::OpenScreen;
use crate::screens::login_fields::{
    LOGIN_LENGTH as LOGIN_MAX, LoginFieldsIds, LoginFieldsState, PASSWORD_LENGTH as PASSWORD_MAX,
    SERVER_HOST_LENGTH as SERVER_MAX,
};
use crate::screens::net_join::LanList;
use crate::screens::net_player::Appearance;

pub const MUTI: FourCC = FourCC(*b"muti");
pub const TOBA: FourCC = FourCC(*b"toba");
pub const GAME: FourCC = FourCC(*b"game");
pub const LANN: FourCC = FourCC(*b"lann");
pub const OKDI: FourCC = FourCC(*b"okdi");
pub const PROG: FourCC = FourCC(*b"prog");
pub const PRDB: FourCC = FourCC(*b"prdb");
pub const PRDN: FourCC = FourCC(*b"prdn");

pub(super) const BG_ART: FourCC = FourCC(*b"inmu");
pub(super) const TITLE_ART: FourCC = FourCC(*b"inmt");
pub(super) const TOP_BAR_ART: FourCC = FourCC(*b"inmv");
pub(super) const LAN_ART: FourCC = FourCC(*b"inmm");
pub(super) const GAME_ART_FALLBACK: FourCC = FourCC(*b"inms");
pub(super) const JTAB_ART: FourCC = FourCC(*b"JTab");
pub(super) const CHECK_ART: FourCC = FourCC(*b"JChB");
pub(super) const OKDI_BG: FourCC = FourCC(*b"IOKx");
pub(super) const OKDI_BTN_ART: FourCC = FourCC(*b"IOKB");
pub(super) const PRDN_BG: FourCC = FourCC(*b"innb");
pub(super) const FLAG_ART: FourCC = FourCC(*b"MFla");
pub(super) const FLAG_MASK_ART: FourCC = FourCC(*b"MFlM");
pub(super) const WHEEL_ART_1: FourCC = FourCC(*b"MIO1");
pub(super) const WHEEL_ART_2: FourCC = FourCC(*b"MIO2");
pub(super) const WHEEL_BLIP_ART: FourCC = FourCC(*b"cosb");
pub(super) const SLIDER_BLIP_ART: FourCC = FourCC(*b"cosc");
pub(super) const NEPI_ART: FourCC = FourCC(*b"nepi");
pub(super) const LOBBY_BG: FourCC = FourCC(*b"JBG1");

pub(super) const STLI_MULT: FourCC = FourCC(*b"mult");
pub(super) const STLI_INMN: FourCC = FourCC(*b"inmn");
pub(super) const STLI_INNS: FourCC = FourCC(*b"inns");

pub const TOBA_PLAYMYTH: i16 = 1;
pub const TOBA_TCPIP: i16 = 2;
pub const TOBA_EXIT: i16 = 3;

pub const LANN_GAMES_LABEL: i16 = 1;
pub const LANN_HOST: i16 = 2;
pub const LANN_JOIN: i16 = 3;
pub const LANN_NICK_LABEL: i16 = 21;
pub const LANN_NICK_EDIT: i16 = 22;
pub const LANN_TEAM_LABEL: i16 = 23;
pub const LANN_TEAM_EDIT: i16 = 24;
pub const LANN_PRIMARY_LABEL: i16 = 25;
pub const LANN_SECONDARY_LABEL: i16 = 26;
pub const LANN_DECAL_LABEL: i16 = 27;
pub const LANN_IP_LABEL: i16 = 28;
pub const LANN_IP_EDIT: i16 = 29;
pub const LANN_FLAG: i16 = 30;
pub const LANN_JOIN_IP: i16 = 31;
pub const LANN_LAN_LIST: i16 = 888;
pub const LANN_PRIMARY: i16 = 1000;
pub const LANN_SECONDARY: i16 = 2000;
pub const LANN_DECAL: i16 = 4000;

pub const GAME_WELCOME: i16 = 5;
pub const GAME_PASSWORD_EDIT: i16 = 6;
pub const GAME_REMEMBER_PW: i16 = 7;
pub const GAME_LOGIN: i16 = 8;
pub const GAME_ACCOUNT_LABEL: i16 = 9;
pub const GAME_PASSWORD_LABEL: i16 = 10;
pub const GAME_INSTRUCTIONS: i16 = 11;
pub const GAME_UPDATE_APP: i16 = 12;
pub const GAME_SERVER_LABEL: i16 = 13;
pub const GAME_SERVER_EDIT: i16 = 14;
pub const GAME_ACCOUNT_EDIT: i16 = 1099;

pub const OKDI_OK: i16 = 1;
pub const OKDI_TITLE: i16 = 3;
pub const OKDI_MESSAGE: i16 = 4;

pub const PROG_CANCEL: i16 = 1;
pub const PROG_TEXT: i16 = 2;
pub const PROG_BAR: i16 = 3;

pub(super) const PRDB_TEXT: i16 = 1;
pub(super) const PRDB_CANCEL: i16 = 2;
pub(super) const PRDB_BAR: i16 = 3;

pub(super) const MULT_WELCOME: usize = 4;
pub(super) const MULT_REMEMBER_PW: usize = 5;
pub(super) const MULT_LOGIN: usize = 6;
pub(super) const MULT_ACCOUNT_NAME: usize = 7;
pub(super) const MULT_ACCOUNT_PW: usize = 8;
pub(super) const MULT_INSTRUCTIONS: usize = 9;
pub(super) const MULT_UPDATE_APP: usize = 10;
pub(super) const MULT_NICKNAME: usize = 11;
pub(super) const MULT_TEAM: usize = 12;
pub(super) const MULT_PRIMARY: usize = 13;
pub(super) const MULT_SECONDARY: usize = 14;
pub(super) const MULT_DECAL: usize = 15;
pub(super) const MULT_GAMES: usize = 17;
pub(super) const MULT_HOST: usize = 18;
pub(super) const MULT_JOIN: usize = 19;
pub(super) const MULT_JOIN_BY_IP: usize = 20;
pub(super) const MULT_IP_LABEL: usize = 21;

pub(super) const INMN_WAITING_FOR: usize = 4;
pub(super) const INMN_WAITING_OTHERS: usize = 5;
pub(super) const INMN_HOST_LOST: usize = 20;
pub(super) const INMN_GAME_NAME: usize = 24;
pub(super) const INMN_CREATE_FAILED: usize = 26;

pub(super) const INNS_ATTEMPTING: usize = 0;
pub(super) const INNS_CANCELLED: usize = 1;
pub(super) const INNS_TIMED_OUT: usize = 2;
pub(super) const INNS_UNABLE: usize = 3;

pub(super) const JOINING_BOX_MS: u64 = 1000;
pub(super) const JOIN_WAIT_MS: u64 = 30_000;
pub(super) const TEXT_MAX: usize = 31;
pub(super) const GUEST_PLACEHOLDER: &[u8] = b"\xdc guest \xdd";
pub(super) const GUEST_CAPTION: &[u8] = b"Guest";
pub(super) const LOGIN_CAPTION: &[u8] = b"Login";
pub(super) const GAME_LOGIN_IDS: LoginFieldsIds = LoginFieldsIds::with_server_host(
    GAME_ACCOUNT_EDIT,
    GAME_PASSWORD_EDIT,
    GAME_REMEMBER_PW,
    GAME_UPDATE_APP,
    GAME_SERVER_EDIT,
);

pub(super) const DARK_BOX_TEXT: RgbColor = TEXT_COLOR;
pub(super) const DARK_BOX_SELECT_BG: RgbColor = PARCHMENT_SELECT_BG;

pub fn open(
    screen: &NetScreen<'_>,
    settings: Option<&MetaserverSettings>,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    if let NetScreen::Notice(notice) = *screen {
        return open_notice(notice, res, stack);
    }
    if matches!(screen, NetScreen::EndBarrier { .. }) {
        return open_end_barrier(screen, res, stack);
    }
    if let NetScreen::Joining(j) = screen
        && j.direct
    {
        return open_direct_joining(res, stack);
    }
    let player = match screen {
        NetScreen::Player(p) => (*p).clone(),
        _ => NetPlayer::default(),
    };
    let address = match screen {
        NetScreen::HostOrJoin(h) => h.address.0.clone(),
        _ => Vec::new(),
    };
    let port = match screen {
        NetScreen::HostOrJoin(h) if h.port != 0 => h.port,
        _ => DEFAULT_PORT,
    };

    let metaserver_enabled = player.metaserver;
    let initial_tab = if matches!(screen, NetScreen::Player(_))
        && metaserver_enabled
        && res.dialog(GAME).is_some()
        && settings.is_none_or(|s| s.use_metaserver)
    {
        NetTab::PlayMyth
    } else {
        NetTab::TcpIp
    };

    if let Some(diba) = open_panel(DIBA, Some(BG_ART), 0, res) {
        stack.push(diba);
    }
    if let Some(muti) = open_panel(MUTI, Some(TITLE_ART), dialog_flags::TRANSPARENT, res) {
        stack.push(muti);
    }
    let top_bar = if let Some((toba, art)) = build_toba(initial_tab, metaserver_enabled, res) {
        stack.push(toba);
        art
    } else {
        res.art(TOP_BAR_ART)
    };

    let art = SharedNetArt {
        top_bar,
        flag: res.art(FLAG_ART),
        mask: res.art(FLAG_MASK_ART),
        nepi: res.art(NEPI_ART),
    };
    let initial_appearance = Appearance::of(&player);
    let login_state = settings
        .map(|s| LoginFieldsState::from_settings(s, true))
        .unwrap_or_default();

    let (tab, sent, last_login) = match initial_tab {
        NetTab::PlayMyth => {
            if let Some(game) = build_game(&initial_appearance, &login_state, &art, res) {
                let sent = read_appearance(&game);
                let read_login = LoginFieldsState::read(&game, GAME_LOGIN_IDS);
                stack.push(game);
                (NetTab::PlayMyth, sent, read_login)
            } else {
                let lann = build_lann(&initial_appearance, &address, &art, res)?;
                let sent = read_appearance(&lann);
                stack.push(lann);
                (NetTab::TcpIp, sent, login_state)
            }
        }
        NetTab::TcpIp => {
            let lann = build_lann(&initial_appearance, &address, &art, res)?;
            let sent = read_appearance(&lann);
            stack.push(lann);
            (NetTab::TcpIp, sent, login_state)
        }
    };

    let default_game_name = {
        let s = res.string_line(STLI_INMN, INMN_GAME_NAME);
        if s.is_empty() {
            b"Stinky Thrall Feet".to_vec()
        } else {
            s.to_vec()
        }
    };

    Some(Box::new(NetSetupScreen {
        tab,
        metaserver_enabled,
        user_switched_tab: false,
        settings_seeded: metaserver_enabled && settings.is_some(),
        original_appearance: sent.clone(),
        sent,
        appearance_changed: false,
        last_login,
        saved_ip: address,
        synced_player: matches!(screen, NetScreen::Player(_)),
        synced_address: false,
        port,
        default_game_name,
        art,
        lan: LanList::default(),
        modal: JoinModalState::new(),
        pending: None,
        appearance_dirty_in_hoj: false,
        pending_metaserver_actions: Vec::new(),
    }))
}
