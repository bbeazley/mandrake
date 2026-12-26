use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_tag::Rect;
use mandrake_tag::font::text_flags;
use mandrake_view::interface_bitmap::InterfaceArt;

use super::widgets::{
    mult_line, style_m3_button_seq, style_m3_checkbox, style_m3_edit, update_flag_preview,
};
use super::*;
use crate::controls::edit::edit_flags;
use crate::controls::list::list_flags;
use crate::core::{Dialog, dialog_flags};
use crate::m3::{
    PARCHMENT_HEADER_INK, PARCHMENT_INK, TEXT_COLOR, open_panel, style_static_colored,
};
use crate::resources::Resources;
use crate::screens::login_fields::LoginFieldsState;
use crate::screens::net_player::{Appearance, split_colors};

pub(super) fn read_appearance(dialog: &Dialog) -> Appearance {
    Appearance::read_dialog(
        dialog,
        LANN_NICK_EDIT,
        LANN_TEAM_EDIT,
        LANN_DECAL,
        LANN_PRIMARY,
        LANN_SECONDARY,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NetTab {
    PlayMyth,
    TcpIp,
}

pub(super) fn update_toba_tabs(
    dialog: &mut Dialog,
    tab: NetTab,
    metaserver_enabled: bool,
    art: Option<Arc<InterfaceArt>>,
    res: &Resources,
) {
    let playmyth_seq = if tab == NetTab::PlayMyth && metaserver_enabled {
        2
    } else {
        1
    };
    let tcpip_seq = if tab == NetTab::TcpIp { 5 } else { 4 };
    style_m3_button_seq(
        dialog,
        TOBA_PLAYMYTH,
        art.clone(),
        playmyth_seq,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    style_m3_button_seq(
        dialog,
        TOBA_TCPIP,
        art,
        tcpip_seq,
        4,
        PARCHMENT_HEADER_INK,
        res,
    );
    dialog.set_enabled_if(TOBA_PLAYMYTH, metaserver_enabled);
    dialog.set_enabled_if(TOBA_TCPIP, true);
}

pub(super) fn build_toba(
    tab: NetTab,
    metaserver_enabled: bool,
    res: &mut Resources,
) -> Option<(Dialog, Option<Arc<InterfaceArt>>)> {
    let mut dialog = open_panel(TOBA, Some(TOP_BAR_ART), dialog_flags::TRANSPARENT, res)?;
    let art = res.art(TOP_BAR_ART);
    update_toba_tabs(&mut dialog, tab, metaserver_enabled, art.clone(), res);
    style_m3_button_seq(
        &mut dialog,
        TOBA_EXIT,
        art.clone(),
        7,
        4,
        PARCHMENT_HEADER_INK,
        res,
    );
    dialog.set_enabled(TOBA_EXIT, true);
    dialog.set_cancel_item(TOBA_EXIT);
    Some((dialog, art))
}

#[derive(Clone)]
pub(super) struct SharedNetArt {
    pub(super) top_bar: Option<Arc<InterfaceArt>>,
    pub(super) flag: Option<Arc<InterfaceArt>>,
    pub(super) mask: Option<Arc<InterfaceArt>>,
    pub(super) nepi: Option<Arc<InterfaceArt>>,
}

pub(super) fn setup_appearance_controls(
    dialog: &mut Dialog,
    shown: &Appearance,
    art: &SharedNetArt,
    res: &mut Resources,
) {
    let nick_label = mult_line(res, MULT_NICKNAME, b"Nickname:");
    let team_label = mult_line(res, MULT_TEAM, b"Team Name:");
    let primary_label = mult_line(res, MULT_PRIMARY, b"Primary Color");
    let secondary_label = mult_line(res, MULT_SECONDARY, b"Secondary Color");
    let decal_label = mult_line(res, MULT_DECAL, b"Personal Decal:");

    for (id, text, flags) in [
        (
            LANN_NICK_LABEL,
            nick_label.as_slice(),
            text_flags::COLOR_CODES,
        ),
        (
            LANN_TEAM_LABEL,
            team_label.as_slice(),
            text_flags::COLOR_CODES,
        ),
        (
            LANN_PRIMARY_LABEL,
            primary_label.as_slice(),
            text_flags::CENTER | text_flags::COLOR_CODES,
        ),
        (
            LANN_SECONDARY_LABEL,
            secondary_label.as_slice(),
            text_flags::CENTER | text_flags::COLOR_CODES,
        ),
        (
            LANN_DECAL_LABEL,
            decal_label.as_slice(),
            text_flags::COLOR_CODES,
        ),
    ] {
        dialog.set_static_text(id, text);
        style_static_colored(dialog, id, 3, PARCHMENT_HEADER_INK, Some(flags), res);
    }

    style_m3_edit(dialog, LANN_NICK_EDIT, 3, DARK_BOX_TEXT, TEXT_MAX, res);
    style_m3_edit(dialog, LANN_TEAM_EDIT, 3, DARK_BOX_TEXT, TEXT_MAX, res);
    dialog.set_edit_text(LANN_NICK_EDIT, &shown.name);
    dialog.set_edit_text(LANN_TEAM_EDIT, &shown.team);

    let colors = split_colors(shown.colors);
    let wheel1 = res.art(WHEEL_ART_1);
    let wheel2 = res.art(WHEEL_ART_2);
    let wheel_blip = res.art(WHEEL_BLIP_ART);
    let slider_blip = res.art(SLIDER_BLIP_ART);
    for (id, color, overlay) in [
        (LANN_PRIMARY, colors[0], wheel1),
        (LANN_SECONDARY, colors[1], wheel2),
    ] {
        if let Some((item, picker)) = dialog.control_mut(id).and_then(|c| c.color_picker_mut()) {
            picker.set_m3_layout(item, overlay, wheel_blip.clone(), slider_blip.clone());
            picker.set_color(item, color);
        }
    }

    if let Some((item, decal)) = dialog
        .control_mut(LANN_DECAL)
        .and_then(|c| c.icon_popup_mut())
    {
        decal.set_information(item, art.nepi.clone(), 0, 3, shown.icon as i16, 2);
        decal.set_columns(item, 16);
        decal.set_colors(item, colors);
    }

    update_flag_preview(
        dialog,
        colors,
        shown.icon as i16,
        art.flag.as_deref(),
        art.mask.as_deref(),
        art.nepi.as_deref(),
    );
}

pub(super) fn update_game_login_controls(dialog: &mut Dialog, enabled: bool) {
    LoginFieldsState::update_login_button(
        dialog,
        GAME_LOGIN_IDS,
        GAME_LOGIN,
        enabled,
        LOGIN_CAPTION,
        GUEST_CAPTION,
    );
    dialog.set_enabled_if(GAME_LOGIN, enabled);
}

pub(super) fn apply_login_state(dialog: &mut Dialog, state: &LoginFieldsState) {
    state.apply_to_dialog(dialog, GAME_LOGIN_IDS);
}

pub(super) fn build_game(
    shown: &Appearance,
    login: &LoginFieldsState,
    art: &SharedNetArt,
    res: &mut Resources,
) -> Option<Dialog> {
    let mut dialog = open_panel(GAME, None, dialog_flags::TRANSPARENT, res)?;
    let lan_art = res.art(LAN_ART);
    if let Some(bg) = lan_art
        .as_ref()
        .filter(|a| a.coll.sequence(0).is_some())
        .cloned()
        .or_else(|| res.art(GAME_ART_FALLBACK))
    {
        dialog.set_background_direct(Some(bg), 0);
    }

    let welcome = mult_line(res, MULT_WELCOME, b"Welcome To PlayMyth.net");
    let instructions = mult_line(
        res,
        MULT_INSTRUCTIONS,
        b"Enter your PlayMyth account login information in the spaces below.",
    );
    let account_label = mult_line(res, MULT_ACCOUNT_NAME, b"Account Name");
    let password_label = mult_line(res, MULT_ACCOUNT_PW, b"Account Password");
    let remember_label = mult_line(res, MULT_REMEMBER_PW, b"Remember Password");
    let update_label = mult_line(res, MULT_UPDATE_APP, b"Update PlayMyth Appearance");
    let login_label = mult_line(res, MULT_LOGIN, LOGIN_CAPTION);

    dialog.set_static_text(GAME_WELCOME, &welcome);
    style_static_colored(
        &mut dialog,
        GAME_WELCOME,
        4,
        PARCHMENT_HEADER_INK,
        Some(text_flags::CENTER | text_flags::COLOR_CODES),
        res,
    );
    dialog.set_static_text(GAME_INSTRUCTIONS, &instructions);
    style_static_colored(
        &mut dialog,
        GAME_INSTRUCTIONS,
        3,
        PARCHMENT_INK,
        Some(text_flags::WRAP | text_flags::COLOR_CODES),
        res,
    );
    for (id, text) in [
        (GAME_ACCOUNT_LABEL, account_label.as_slice()),
        (GAME_PASSWORD_LABEL, password_label.as_slice()),
    ] {
        dialog.set_static_text(id, text);
        style_static_colored(
            &mut dialog,
            id,
            3,
            PARCHMENT_HEADER_INK,
            Some(text_flags::COLOR_CODES),
            res,
        );
    }

    style_m3_edit(
        &mut dialog,
        GAME_ACCOUNT_EDIT,
        3,
        DARK_BOX_TEXT,
        LOGIN_MAX,
        res,
    );
    style_m3_edit(
        &mut dialog,
        GAME_PASSWORD_EDIT,
        3,
        DARK_BOX_TEXT,
        PASSWORD_MAX,
        res,
    );
    if let Some((item, edit)) = dialog
        .control_mut(GAME_PASSWORD_EDIT)
        .and_then(|c| c.edit_mut())
    {
        edit.set_flag(item, edit_flags::PASSWORD, true);
        edit.set_placeholder(item, GUEST_PLACEHOLDER);
    }

    dialog.set_button_caption(GAME_REMEMBER_PW, &remember_label);
    style_m3_checkbox(&mut dialog, GAME_REMEMBER_PW, 3, PARCHMENT_INK, res);
    dialog.set_button_caption(GAME_UPDATE_APP, &update_label);
    style_m3_checkbox(&mut dialog, GAME_UPDATE_APP, 3, PARCHMENT_INK, res);

    dialog.add_control(
        FourCC(*b"stat"),
        GAME_SERVER_LABEL,
        Rect::new(730, 274, 758, 696),
        b"Server (host:port):",
        res,
    );
    style_static_colored(
        &mut dialog,
        GAME_SERVER_LABEL,
        3,
        PARCHMENT_HEADER_INK,
        Some(text_flags::COLOR_CODES),
        res,
    );
    dialog.add_control(
        FourCC(*b"edit"),
        GAME_SERVER_EDIT,
        Rect::new(760, 278, 804, 696),
        b"",
        res,
    );
    style_m3_edit(
        &mut dialog,
        GAME_SERVER_EDIT,
        3,
        DARK_BOX_TEXT,
        SERVER_MAX,
        res,
    );
    if let Some((item, edit)) = dialog
        .control_mut(GAME_SERVER_EDIT)
        .and_then(|c| c.edit_mut())
    {
        edit.set_flag(item, edit_flags::NO_BOX, false);
    }

    let (login_art, login_seq, login_color) = if lan_art
        .as_ref()
        .is_some_and(|a| a.coll.sequence(6).is_some())
    {
        (lan_art, 6, PARCHMENT_HEADER_INK)
    } else {
        (res.art(JTAB_ART), 0, TEXT_COLOR)
    };
    style_m3_button_seq(
        &mut dialog,
        GAME_LOGIN,
        login_art,
        login_seq,
        4,
        login_color,
        res,
    );
    dialog.set_button_caption(GAME_LOGIN, &login_label);

    setup_appearance_controls(&mut dialog, shown, art, res);
    apply_login_state(&mut dialog, login);
    update_game_login_controls(&mut dialog, true);

    dialog.set_focus(GAME_ACCOUNT_EDIT);
    dialog.set_default_item(GAME_LOGIN);
    Some(dialog)
}

pub(super) fn build_lann(
    shown: &Appearance,
    address: &[u8],
    art: &SharedNetArt,
    res: &mut Resources,
) -> Option<Dialog> {
    let mut dialog = open_panel(LANN, None, dialog_flags::TRANSPARENT, res)?;
    let lan_art = res.art(LAN_ART);
    if let Some(bg) = lan_art.clone() {
        dialog.set_background_direct(Some(bg), 1);
    }

    // Override static/button strings explicitly from stli mult because patch updates shifted indices.
    let games_label = mult_line(res, MULT_GAMES, b"Games On The Network:");
    let host_label = mult_line(res, MULT_HOST, b"Host Game");
    let join_label = mult_line(res, MULT_JOIN, b"Join Game");
    let join_ip_label = mult_line(res, MULT_JOIN_BY_IP, b"Join By IP");
    let ip_label = mult_line(res, MULT_IP_LABEL, b"IP Address To Join");

    for (id, text, flags) in [
        (
            LANN_GAMES_LABEL,
            games_label.as_slice(),
            text_flags::COLOR_CODES,
        ),
        (LANN_IP_LABEL, ip_label.as_slice(), text_flags::COLOR_CODES),
    ] {
        dialog.set_static_text(id, text);
        style_static_colored(&mut dialog, id, 3, PARCHMENT_HEADER_INK, Some(flags), res);
    }

    style_m3_button_seq(
        &mut dialog,
        LANN_HOST,
        lan_art.clone(),
        8,
        4,
        PARCHMENT_HEADER_INK,
        res,
    );
    dialog.set_button_caption(LANN_HOST, &host_label);
    style_m3_button_seq(
        &mut dialog,
        LANN_JOIN,
        lan_art,
        10,
        4,
        PARCHMENT_HEADER_INK,
        res,
    );
    dialog.set_button_caption(LANN_JOIN, &join_label);

    dialog.add_control(
        FourCC(*b"butt"),
        LANN_JOIN_IP,
        Rect::new(626, 555, 671, 720),
        &join_ip_label,
        res,
    );
    let jtab = res.art(JTAB_ART);
    style_m3_button_seq(&mut dialog, LANN_JOIN_IP, jtab, 0, 3, TEXT_COLOR, res);

    style_m3_edit(&mut dialog, LANN_IP_EDIT, 3, PARCHMENT_INK, 128, res);
    if let Some((item, edit)) = dialog.control_mut(LANN_IP_EDIT).and_then(|c| c.edit_mut()) {
        edit.set_flag(item, edit_flags::NO_BOX, false);
        edit.set_color(item, DARK_BOX_TEXT);
    }
    dialog.set_edit_text(LANN_IP_EDIT, address);

    setup_appearance_controls(&mut dialog, shown, art, res);

    if let Some(list) = dialog.list_mut(LANN_LAN_LIST) {
        list.set_flag(list_flags::FRAME, false);
        list.set_flag(list_flags::FOCUS_RING, false);
        list.set_flag(list_flags::TILED_TRACK, false);
        list.set_font(res.m3_font(3).cloned());
        list.set_row_colors(
            DARK_BOX_TEXT,
            [0x8000, 0x7400, 0x5800],
            DARK_BOX_SELECT_BG,
            PARCHMENT_INK,
        );
        list.set_double_click_item(LANN_JOIN);
    }

    dialog.set_default_item(LANN_JOIN_IP);
    Some(dialog)
}
