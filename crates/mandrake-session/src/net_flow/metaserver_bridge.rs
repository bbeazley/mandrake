use super::NetState;
use crate::action::Request;
use crate::metaserver::{
    MetaserverAction, MetaserverConfig, MetaserverEvent, MetaserverRequest, MetaserverScreen,
    MetaserverSession, MetaserverSessionEvent, MetaserverSettings, MetaserverStartupTarget,
    SessionBridge,
};
use crate::net::{ChatLine, GameKind};
use crate::session::{Session, State};

impl Session {
    pub fn set_metaserver_config(&mut self, config: MetaserverConfig) {
        if let Some(ms) = &mut self.metaserver {
            ms.update_config(config);
            ms.set_auto_fetch_plugins(self.plugin_fetch_state.auto_fetch);
            if let Some(target) = self.pending_metaserver_startup_target.take() {
                ms.set_startup_target(Some(target));
            }
        } else {
            let mut ms = MetaserverSession::new(config);
            ms.set_auto_fetch_plugins(self.plugin_fetch_state.auto_fetch);
            if let Some(target) = self.pending_metaserver_startup_target.take() {
                ms.set_startup_target(Some(target));
            }
            self.metaserver = Some(ms);
        }
        let available = self.metaserver_available();
        if let State::Net(NetState::Player(p) | NetState::Protocol(_, p)) = &mut self.state {
            p.metaserver = available;
        }
    }

    pub fn set_metaserver_startup_target(&mut self, target: Option<MetaserverStartupTarget>) {
        if let Some(ms) = &mut self.metaserver {
            ms.set_startup_target(target);
            self.pending_metaserver_startup_target = None;
        } else {
            self.pending_metaserver_startup_target = target;
        }
    }

    pub fn metaserver_startup_target(&self) -> Option<&MetaserverStartupTarget> {
        self.metaserver
            .as_ref()
            .and_then(MetaserverSession::startup_target)
            .or(self.pending_metaserver_startup_target.as_ref())
    }

    pub fn metaserver_config(&self) -> Option<&MetaserverConfig> {
        self.metaserver.as_ref().map(MetaserverSession::config)
    }

    pub fn enable_metaserver(&mut self, config: MetaserverConfig) {
        self.set_metaserver_config(config);
    }

    pub fn metaserver_available(&self) -> bool {
        matches!(
            self.game_kind,
            GameKind::Myth2 | GameKind::Tfl | GameKind::Myth3
        ) && self.metaserver.is_some()
    }

    pub fn metaserver_settings(&self) -> Option<&MetaserverSettings> {
        self.metaserver.as_ref().map(MetaserverSession::settings)
    }

    pub fn metaserver_screen(&self) -> Option<MetaserverScreen<'_>> {
        self.metaserver.as_ref().and_then(MetaserverSession::screen)
    }

    pub fn metaserver_connected(&self) -> bool {
        self.metaserver
            .as_ref()
            .is_some_and(MetaserverSession::connected)
    }

    pub fn metaserver_connection_died_in_game(&self) -> bool {
        self.metaserver
            .as_ref()
            .is_some_and(MetaserverSession::connection_lost_in_game)
    }

    pub fn active_game_is_metaserver(&self) -> bool {
        self.metaserver
            .as_ref()
            .is_some_and(MetaserverSession::active_game_is_metaserver)
    }

    pub fn active_game_uses_greeting(&self) -> bool {
        !self.active_game_is_metaserver()
    }

    pub fn metaserver_autohost_armed(&self) -> bool {
        self.metaserver
            .as_ref()
            .is_some_and(MetaserverSession::autohost_armed)
    }

    pub fn drain_metaserver_requests(&mut self) -> Vec<MetaserverRequest> {
        self.metaserver
            .as_mut()
            .map_or_else(Vec::new, MetaserverSession::drain_requests)
    }

    pub fn metaserver_action(&mut self, action: MetaserverAction) {
        if !self.metaserver_available() {
            return;
        }
        if matches!(action, MetaserverAction::Connect { .. })
            && let State::Net(NetState::Player(p)) = &self.state
        {
            let p = p.clone();
            let settings = self.net_settings_mut();
            let prev = settings.clone();
            settings.set_name(&p.name);
            settings.set_team(&p.team);
            settings.icon = p.icon;
            settings.colors = p.colors;
            if *settings != prev {
                let saved = settings.clone();
                self.requests.push(Request::SaveNetPlayer(saved));
            }
        }
        let on_net_player = matches!(self.state, State::Net(NetState::Player(_)));
        let game_kind = self.game_kind;
        let appearance = self.net_settings().player_data().appearance;
        let bridge = match &mut self.metaserver {
            Some(ms) => ms.handle_action(action, game_kind, &appearance, on_net_player),
            None => SessionBridge::None,
        };
        self.apply_metaserver_bridge(bridge);
    }

    pub fn metaserver_event(&mut self, event: MetaserverSessionEvent) {
        if self.metaserver.is_none() {
            return;
        }
        let game_kind = self.game_kind;
        let installed = self.effective_installed_plugins();
        let foundation = self.metaserver_foundation_checksum();
        let tfl_data = self.tfl_data;
        let tfl_external_plugins = self.tfl_external_plugins.clone();
        let hosted_name = self
            .net_game()
            .filter(|n| n.lobby.host)
            .map(|n| n.lobby.description.game_name.clone());
        let compat = crate::metaserver::MetaserverCompatContext {
            game_kind,
            installed_plugins: &installed,
            foundation_checksum: foundation,
            tfl_data,
            tfl_external_plugins: &tfl_external_plugins,
            hosted_game_name: hosted_name.as_deref(),
        };
        let bridge = match &mut self.metaserver {
            Some(ms) => ms.handle_event(event, &compat),
            None => SessionBridge::None,
        };
        self.apply_metaserver_bridge(bridge);
    }

    pub fn metaserver_wire_event(&mut self, event: MetaserverEvent) {
        self.metaserver_event(MetaserverSessionEvent::Wire(event));
    }

    pub(in crate::session) fn apply_metaserver_bridge(&mut self, bridge: SessionBridge) {
        match bridge {
            SessionBridge::None => {}
            SessionBridge::ReturnToNetPlayer => {
                self.state = State::Net(self.net_player());
            }
            SessionBridge::ReturnToMainMenu => {
                self.state = State::MainMenu;
                if self.tfl.is_some() {
                    self.subgame_after_network::<crate::session::tfl_flow::TflFlow>();
                } else if self.m3.is_some() {
                    self.subgame_after_network::<crate::session::m3_flow::M3Flow>();
                }
            }
            SessionBridge::LaunchHost {
                name,
                password,
                port,
                room_id,
                autohost,
            } => {
                self.host_metaserver_game(name, password, port, room_id, autohost);
            }
            SessionBridge::LaunchJoin { address, password } => {
                self.join(address, password);
                if let State::Net(NetState::Joining(joining, _)) = &mut self.state {
                    joining.direct = true;
                }
            }
            SessionBridge::NotifyLobbyDisconnected => {
                if let Some(net) = self.net_game_mut() {
                    net.lobby
                        .chat
                        .push(ChatLine::notice(b"Connection to metaserver lost."));
                }
            }
            SessionBridge::ReloadPlugins => {
                self.requests.push(Request::ReloadPlugins);
            }
            SessionBridge::ResolveMissingPlugins { source, plugins } => {
                self.begin_plugin_resolve(source, plugins, true);
            }
        }
    }

    pub(in crate::session) fn finish_net_game_return(&mut self) -> bool {
        if self
            .metaserver
            .as_mut()
            .is_some_and(MetaserverSession::return_to_room)
        {
            self.state = State::MainMenu;
            true
        } else {
            false
        }
    }

    pub(in crate::session) fn sync_metaserver_hosted_game(&mut self) {
        let hosted = self
            .net_game()
            .filter(|n| n.lobby.host)
            .map(|n| (n.lobby.description.clone(), n.lobby.metaserver_locked()));
        if let (Some(ms), Some((description, locked))) = (&mut self.metaserver, hosted) {
            ms.sync_hosted_game(&description, locked);
        }
    }

    pub(in crate::session) fn metaserver_foundation_checksum(&self) -> u32 {
        if self.game_kind == GameKind::Myth3 {
            self.m3_foundation_checksum()
        } else {
            self.networking
                .as_ref()
                .map_or(0, |n| n.foundation_checksum)
        }
    }

    pub(in crate::session) fn recompute_metaserver_compatibility(&mut self) {
        let game_kind = self.game_kind;
        let installed = self.effective_installed_plugins();
        let foundation = self.metaserver_foundation_checksum();
        let tfl_data = self.tfl_data;
        let tfl_external_plugins = self.tfl_external_plugins.clone();
        if let Some(ms) = &mut self.metaserver {
            ms.recompute_game_compatibility(
                game_kind,
                &installed,
                foundation,
                tfl_data,
                &tfl_external_plugins,
            );
        }
    }
}
