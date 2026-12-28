use mandrake_common::FourCC;
use mandrake_session::net::NetScreen;
use mandrake_session::{Action, MetaserverAction, MetaserverSettings, Screen, Text};

use super::modals::JoinModalState;
use super::panels::{
    NetTab, SharedNetArt, apply_login_state, build_game, build_lann, read_appearance,
    update_game_login_controls, update_toba_tabs,
};
use super::widgets::update_flag_preview;
use super::*;
use crate::core::{Dialog, DialogStack};
use crate::m3::modals::close_if_top;
use crate::resources::Resources;
use crate::screens::login_fields::LoginFieldsState;
use crate::screens::net_join::LanList;
use crate::screens::net_player::{Appearance, split_colors};
use crate::screens::{OpenScreen, ScreenFrame};

#[derive(Debug, Clone)]
pub(super) enum PendingAction {
    Host { autohost: bool },
    JoinLan(Text),
    JoinIp(Text),
    MetaserverConnect,
    ExitToMenu,
}

pub(super) struct NetSetupScreen {
    pub(super) tab: NetTab,
    pub(super) metaserver_enabled: bool,
    pub(super) user_switched_tab: bool,
    pub(super) settings_seeded: bool,
    pub(super) original_appearance: Appearance,
    pub(super) sent: Appearance,
    pub(super) appearance_changed: bool,
    pub(super) last_login: LoginFieldsState,
    pub(super) saved_ip: Vec<u8>,
    pub(super) synced_player: bool,
    pub(super) synced_address: bool,
    pub(super) port: u16,
    pub(super) default_game_name: Vec<u8>,
    pub(super) art: SharedNetArt,
    pub(super) lan: LanList,
    pub(super) modal: JoinModalState,
    pub(super) pending: Option<PendingAction>,
    pub(super) appearance_dirty_in_hoj: bool,
    pub(super) pending_metaserver_actions: Vec<MetaserverAction>,
}

impl NetSetupScreen {
    pub(super) const fn active_panel_id(&self) -> FourCC {
        match self.tab {
            NetTab::PlayMyth => GAME,
            NetTab::TcpIp => LANN,
        }
    }

    pub(super) fn switch_tab(
        &mut self,
        next: NetTab,
        stack: &mut DialogStack,
        res: &mut Resources,
    ) -> bool {
        if self.tab == next {
            return false;
        }
        let current_id = self.active_panel_id();
        let current_appearance = stack
            .find(current_id)
            .map(read_appearance)
            .unwrap_or_else(|| self.sent.clone());
        match self.tab {
            NetTab::PlayMyth => {
                if let Some(game) = stack.find(GAME) {
                    self.last_login = LoginFieldsState::read(game, GAME_LOGIN_IDS);
                }
            }
            NetTab::TcpIp => {
                if let Some(lann) = stack.find(LANN) {
                    self.saved_ip = lann.edit_text_slice(LANN_IP_EDIT).to_vec();
                }
                self.lan.close();
            }
        }
        let replacement = match next {
            NetTab::PlayMyth => build_game(&current_appearance, &self.last_login, &self.art, res),
            NetTab::TcpIp => build_lann(&current_appearance, &self.saved_ip, &self.art, res),
        };
        let Some(panel) = replacement else {
            return false;
        };
        close_if_top(stack, current_id);
        stack.push(panel);
        self.tab = next;
        if let Some(toba) = stack.find_mut(TOBA) {
            update_toba_tabs(
                toba,
                self.tab,
                self.metaserver_enabled,
                self.art.top_bar.clone(),
                res,
            );
        }
        true
    }

    pub(super) fn emit_metaserver_connect(
        &mut self,
        stack: &DialogStack,
        actions: &mut Vec<Action>,
    ) {
        if let Some(game) = stack.find(GAME) {
            let now = read_appearance(game);
            if now != self.sent || self.appearance_dirty_in_hoj {
                actions.push(now.action());
                self.sent = now;
                self.appearance_dirty_in_hoj = false;
            }
            let state = LoginFieldsState::read(game, GAME_LOGIN_IDS);
            self.last_login
                .emit_connect(state, true, &mut self.pending_metaserver_actions);
        }
    }

    pub(super) fn dispatch_action_for_hoj(&mut self, action: PendingAction, out: &mut Vec<Action>) {
        match action {
            PendingAction::Host { autohost } => out.push(Action::HostGame {
                name: Text(self.default_game_name.clone()),
                password: Text::default(),
                port: self.port,
                autohost,
            }),
            PendingAction::JoinLan(address) => out.push(Action::JoinLanGame {
                address,
                password: Text::default(),
            }),
            PendingAction::JoinIp(address) => out.push(Action::JoinByAddress {
                address,
                password: Text::default(),
            }),
            PendingAction::MetaserverConnect | PendingAction::ExitToMenu => {}
        }
    }

    pub(super) fn update_buttons(&self, dialog: &mut Dialog, idle: bool) {
        let has_lan = dialog.selected_list_value(LANN_LAN_LIST).is_some();
        let has_ip = !dialog.edit_text_slice(LANN_IP_EDIT).is_empty();
        dialog.set_enabled_if(LANN_HOST, idle);
        dialog.set_enabled_if(LANN_JOIN, idle && (has_lan || has_ip));
        dialog.set_enabled_if(LANN_JOIN_IP, idle && has_ip);
    }
}

impl OpenScreen for NetSetupScreen {
    fn sync_metaserver_settings(
        &mut self,
        settings: Option<&MetaserverSettings>,
        stack: &mut DialogStack,
        res: &mut Resources,
    ) {
        if self.settings_seeded || !self.metaserver_enabled {
            return;
        }
        let Some(settings) = settings else {
            return;
        };
        let state = LoginFieldsState::from_settings(settings, true);
        self.last_login = state.clone();
        if settings.use_metaserver && !self.user_switched_tab && self.tab != NetTab::PlayMyth {
            let _ = self.switch_tab(NetTab::PlayMyth, stack, res);
        }
        if let Some(game) = stack.find_mut(GAME) {
            apply_login_state(game, &state);
            update_game_login_controls(game, self.metaserver_enabled);
            self.last_login = LoginFieldsState::read(game, GAME_LOGIN_IDS);
        }
        self.settings_seeded = true;
    }

    fn drain_metaserver_actions(&mut self, out: &mut Vec<MetaserverAction>) {
        out.append(&mut self.pending_metaserver_actions);
    }

    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Net(net) = screen else {
            return;
        };

        if let NetScreen::Player(p) = net {
            if p.metaserver != self.metaserver_enabled {
                self.metaserver_enabled = p.metaserver;
                if !self.metaserver_enabled && self.tab == NetTab::PlayMyth {
                    let _ = self.switch_tab(NetTab::TcpIp, frame.stack, frame.res);
                } else if let Some(toba) = frame.stack.find_mut(TOBA) {
                    update_toba_tabs(
                        toba,
                        self.tab,
                        self.metaserver_enabled,
                        self.art.top_bar.clone(),
                        frame.res,
                    );
                }
            }
            if !self.synced_player {
                self.synced_player = true;
                let panel_id = self.active_panel_id();
                if let Some(panel) = frame.stack.find_mut(panel_id) {
                    let shown = Appearance::of(p);
                    panel.set_edit_text(LANN_NICK_EDIT, &shown.name);
                    panel.set_edit_text(LANN_TEAM_EDIT, &shown.team);
                    let colors = split_colors(shown.colors);
                    for (id, color) in [(LANN_PRIMARY, colors[0]), (LANN_SECONDARY, colors[1])] {
                        if let Some((item, picker)) =
                            panel.control_mut(id).and_then(|c| c.color_picker_mut())
                        {
                            picker.set_color(item, color);
                        }
                    }
                    if let Some((item, decal)) = panel
                        .control_mut(LANN_DECAL)
                        .and_then(|c| c.icon_popup_mut())
                    {
                        decal.set_value(item, shown.icon as i16);
                        decal.set_colors(item, colors);
                    }
                    update_flag_preview(
                        panel,
                        colors,
                        shown.icon as i16,
                        self.art.flag.as_deref(),
                        self.art.mask.as_deref(),
                        self.art.nepi.as_deref(),
                    );
                    self.sent = read_appearance(panel);
                    self.original_appearance = self.sent.clone();
                }
            }
        }

        if let NetScreen::HostOrJoin(h) = net {
            if h.port != 0 {
                self.port = h.port;
            }
            if !self.synced_address && !h.address.0.is_empty() {
                self.synced_address = true;
                if self.saved_ip.is_empty() {
                    self.saved_ip = h.address.0.clone();
                }
                if let Some(lann) = frame.stack.find_mut(LANN)
                    && lann.edit_text_slice(LANN_IP_EDIT).is_empty()
                {
                    lann.set_edit_text(LANN_IP_EDIT, &h.address.0);
                }
            }
        }

        if !matches!(net, NetScreen::HostOrJoin(_)) || self.tab != NetTab::TcpIp {
            self.lan.close();
        }

        if self.modal.sync(net, false, frame) {
            return;
        }

        // Handle pending multi-step transitions cleanly across Player <-> HostOrJoin.
        if let Some(pending) = self.pending.clone() {
            match (net, pending) {
                (NetScreen::Player(_), PendingAction::ExitToMenu) => {
                    self.pending = None;
                    frame.out.actions.push(Action::Cancel);
                    return;
                }
                (NetScreen::Player(_), PendingAction::MetaserverConnect) => {
                    self.pending = None;
                    self.emit_metaserver_connect(frame.stack, &mut frame.out.actions);
                    return;
                }
                (NetScreen::Player(_), action) => {
                    let panel_id = self.active_panel_id();
                    if let Some(panel) = frame.stack.find(panel_id) {
                        let now = read_appearance(panel);
                        if now != self.sent || self.appearance_dirty_in_hoj {
                            frame.out.actions.push(now.action());
                            self.sent = now;
                            self.appearance_dirty_in_hoj = false;
                        }
                    }
                    let _ = action;
                    frame.out.actions.push(Action::Ok);
                    return;
                }
                (NetScreen::Protocol(_), PendingAction::ExitToMenu) => {
                    self.pending = None;
                    frame.out.actions.push(Action::Cancel);
                    return;
                }
                (NetScreen::Protocol(_), PendingAction::MetaserverConnect) => {
                    frame.out.actions.push(Action::ChooseMetaserver);
                    return;
                }
                (NetScreen::Protocol(_), _) => {
                    frame.out.actions.push(Action::Ok);
                    return;
                }
                (NetScreen::HostOrJoin(h), PendingAction::MetaserverConnect)
                    if !h.hosting && h.host_failed.is_none() =>
                {
                    frame.out.actions.push(Action::Cancel);
                    return;
                }
                (NetScreen::HostOrJoin(h), action) if !h.hosting && h.host_failed.is_none() => {
                    self.pending = None;
                    self.dispatch_action_for_hoj(action, &mut frame.out.actions);
                    return;
                }
                _ => {}
            }
        }

        // Sync appearance controls (live flag/decal recolor + SetNetPlayer when in Player state).
        let panel_id = self.active_panel_id();
        if let Some(panel) = frame.stack.find_mut(panel_id)
            && !self.sent.matches_dialog(
                panel,
                LANN_NICK_EDIT,
                LANN_TEAM_EDIT,
                LANN_DECAL,
                LANN_PRIMARY,
                LANN_SECONDARY,
            )
        {
            let now = read_appearance(panel);
            if !self.appearance_changed && now != self.original_appearance {
                self.appearance_changed = true;
                if panel_id == GAME {
                    panel.set_checked(GAME_UPDATE_APP, true);
                } else {
                    self.last_login.update_appearance = true;
                }
            }
            let colors = split_colors(now.colors);
            if let Some((item, decal)) = panel
                .control_mut(LANN_DECAL)
                .and_then(|c| c.icon_popup_mut())
            {
                decal.set_colors(item, colors);
            }
            update_flag_preview(
                panel,
                colors,
                now.icon as i16,
                self.art.flag.as_deref(),
                self.art.mask.as_deref(),
                self.art.nepi.as_deref(),
            );
            if matches!(net, NetScreen::Player(_)) {
                frame.out.actions.push(now.action());
                self.sent = now;
            } else {
                self.appearance_dirty_in_hoj = true;
            }
        }

        if self.tab == NetTab::PlayMyth
            && self.metaserver_enabled
            && let Some(game) = frame.stack.find_mut(GAME)
        {
            update_game_login_controls(game, true);
            let now_login = LoginFieldsState::read(game, GAME_LOGIN_IDS);
            self.last_login
                .sync_changes(now_login, true, &mut self.pending_metaserver_actions);
        }

        let target = match net {
            NetScreen::HostOrJoin(h) if !h.hosting && self.tab == NetTab::TcpIp => h.lan_broadcast,
            _ => None,
        };
        if self.tab == NetTab::TcpIp
            && let Some(lann) = frame.stack.find_mut(LANN)
        {
            self.lan.poll(
                target,
                frame.input.now_ms,
                lann,
                LANN_LAN_LIST,
                false,
                "M3 lann",
            );
        }

        let idle = match net {
            NetScreen::Player(_) | NetScreen::Protocol(_) => true,
            NetScreen::HostOrJoin(h) => !h.hosting && h.host_failed.is_none(),
            _ => false,
        };

        let hits: Vec<(FourCC, i16)> = frame.hits.iter().map(|h| (h.dialog, h.item)).collect();
        for (dlg, item) in hits {
            match (dlg, item) {
                (TOBA, TOBA_EXIT) => {
                    if matches!(net, NetScreen::HostOrJoin(_)) {
                        self.pending = Some(PendingAction::ExitToMenu);
                    }
                    frame.out.actions.push(Action::Cancel);
                    return;
                }
                (TOBA, TOBA_PLAYMYTH) if self.metaserver_enabled && idle => {
                    self.user_switched_tab = true;
                    if self.switch_tab(NetTab::PlayMyth, frame.stack, frame.res) {
                        if matches!(net, NetScreen::HostOrJoin(_)) {
                            frame.out.actions.push(Action::Cancel);
                        } else if matches!(net, NetScreen::Protocol(_)) {
                            frame.out.actions.push(Action::ChooseMetaserver);
                        }
                    }
                    return;
                }
                (TOBA, TOBA_TCPIP) if idle => {
                    self.user_switched_tab = true;
                    let _ = self.switch_tab(NetTab::TcpIp, frame.stack, frame.res);
                    if matches!(net, NetScreen::Player(_) | NetScreen::Protocol(_)) {
                        if let Some(lann) = frame.stack.find(LANN) {
                            let now = read_appearance(lann);
                            if now != self.sent {
                                frame.out.actions.push(now.action());
                                self.sent = now;
                            }
                        }
                        frame.out.actions.push(Action::Ok);
                    }
                    return;
                }
                (GAME, GAME_LOGIN) if self.metaserver_enabled && idle => {
                    match net {
                        NetScreen::Player(_) => {
                            self.emit_metaserver_connect(frame.stack, &mut frame.out.actions);
                        }
                        NetScreen::HostOrJoin(_) => {
                            self.pending = Some(PendingAction::MetaserverConnect);
                            frame.out.actions.push(Action::Cancel);
                        }
                        NetScreen::Protocol(_) => {
                            self.pending = Some(PendingAction::MetaserverConnect);
                            frame.out.actions.push(Action::ChooseMetaserver);
                        }
                        _ => {}
                    }
                    return;
                }
                (LANN, LANN_HOST) if idle => {
                    self.trigger_net_op(
                        net,
                        PendingAction::Host {
                            autohost: frame.input.shift_held,
                        },
                        &mut frame.out.actions,
                    );
                    return;
                }
                (LANN, LANN_JOIN) if idle => {
                    let Some(lann) = frame.stack.find(LANN) else {
                        continue;
                    };
                    let lan = lann
                        .selected_list_value(LANN_LAN_LIST)
                        .and_then(|v| self.lan.address(v));
                    let ip = lann.edit_text_slice(LANN_IP_EDIT).to_vec();
                    let op = if let Some(addr) = lan {
                        Some(PendingAction::JoinLan(Text(addr.to_string().into_bytes())))
                    } else if !ip.is_empty() {
                        Some(PendingAction::JoinIp(Text(ip)))
                    } else {
                        None
                    };
                    if let Some(op) = op {
                        self.trigger_net_op(net, op, &mut frame.out.actions);
                        return;
                    }
                }
                (LANN, LANN_JOIN_IP) if idle => {
                    let ip = frame
                        .stack
                        .find(LANN)
                        .map(|d| d.edit_text_slice(LANN_IP_EDIT).to_vec())
                        .unwrap_or_default();
                    if !ip.is_empty() {
                        self.trigger_net_op(
                            net,
                            PendingAction::JoinIp(Text(ip)),
                            &mut frame.out.actions,
                        );
                        return;
                    }
                }
                _ => {}
            }
        }

        if self.tab == NetTab::TcpIp
            && let Some(lann) = frame.stack.find_mut(LANN)
        {
            self.update_buttons(lann, idle);
        }
    }
}

impl NetSetupScreen {
    pub(super) fn trigger_net_op(
        &mut self,
        net: &NetScreen<'_>,
        op: PendingAction,
        out: &mut Vec<Action>,
    ) {
        match net {
            NetScreen::HostOrJoin(_) if !self.appearance_dirty_in_hoj => {
                self.dispatch_action_for_hoj(op, out);
            }
            NetScreen::HostOrJoin(_) => {
                self.pending = Some(op);
                out.push(Action::Cancel);
            }
            NetScreen::Player(_) | NetScreen::Protocol(_) => {
                self.pending = Some(op);
                out.push(Action::Ok);
            }
            _ => {}
        }
    }
}
