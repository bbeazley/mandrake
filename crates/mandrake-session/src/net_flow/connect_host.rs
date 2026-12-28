use mandrake_common::FourCC;

use super::{NetGame, NetState, metaserver_join_failure_message};
use crate::action::Request;
use crate::catalog::ENTRY_NET_MASK;
use crate::net::{
    GameDescription, GameKind, JoinFailed, JoinFailure, JoinRequest, Joining, Lobby, NetRequest,
    PlayerData, PluginList, host_description, m3_host_description, tfl_host_description,
};
use crate::session::{Session, State};
use crate::text::Text;

impl Session {
    pub(in crate::session) fn join_by_address(&mut self, address: Text, password: Text) {
        let settings = self.net_settings_mut();
        if settings.address != address {
            settings.address = address.clone();
            let settings = settings.clone();
            self.requests.push(Request::SaveNetPlayer(settings));
        }
        self.join(address, password);
    }

    pub(in crate::session) fn join_lan_game(&mut self, address: Text, password: Text) {
        self.join(address, password);
    }

    pub(in crate::session) fn direct_server(&self) -> Option<Text> {
        self.networking.as_ref().and_then(|n| n.server.clone())
    }

    pub(in crate::session) fn join_direct(&mut self, server: Text, password: Text) {
        tracing::info!(
            server = %String::from_utf8_lossy(&server.0),
            "session: joining the site's server"
        );
        self.join(server, password);
        if let State::Net(NetState::Joining(joining, _)) = &mut self.state {
            joining.direct = true;
        }
    }

    pub(in crate::session) fn our_player_data(&self) -> PlayerData {
        let mut p = self.net_settings().player_data();
        if self.game_kind == GameKind::Tfl {
            p.version = mandrake_net::player_data::TFL_PLAYER_VERSION;
        }
        if let Some(ms) = self
            .metaserver
            .as_ref()
            .filter(|m| m.active_game_is_metaserver())
        {
            p.metaserver = 1;
            p.metaserver_id = ms.user_id() as i32;
            if let Some(canonical) = ms.canonical_appearance() {
                p.appearance = canonical;
            }
            p.appearance.rank = ms.rank_icon();
        }
        p
    }

    pub(in crate::session) fn join(&mut self, address: Text, password: Text) {
        let settings = self.net_settings();
        self.net_push(NetRequest::Join {
            address: address.clone(),
            request: Box::new(JoinRequest {
                name: settings.name_text().0,
                password: password.0,
                player: self.our_player_data(),
            }),
        });
        self.state = State::Net(NetState::Joining(
            Joining {
                address,
                id: None,
                direct: false,
            },
            Box::default(),
        ));
    }

    pub(in crate::session) fn build_host_description(
        &self,
        name: &Text,
        password: &Text,
    ) -> GameDescription {
        match self.game_kind {
            GameKind::Myth2 => {
                let foundation = self
                    .networking
                    .as_ref()
                    .map_or(0, |n| n.foundation_checksum);
                let mut description = host_description(name, password, foundation);
                let (mapsets, _, _) = self.build_options_mapsets();
                if let Some(map) = mapsets
                    .iter()
                    .flat_map(|m| &m.maps)
                    .find(|m| m.mesh.0 == description.parameters.mesh)
                {
                    description.map_name = map.name.0.clone();
                }
                description
            }
            GameKind::Tfl => tfl_host_description(name, password, self.tfl_data),
            GameKind::Myth3 => {
                let default_map = self.default_m3_mp_map();
                let default_ref = default_map
                    .as_ref()
                    .map(|(mesh, map_name)| (*mesh, map_name.as_slice()));
                m3_host_description(
                    name,
                    password,
                    self.m3_foundation_checksum(),
                    default_ref,
                    PluginList::default(),
                )
            }
        }
    }

    fn apply_autohost_observer_seat(
        game_kind: GameKind,
        autohost: bool,
        description: &mut GameDescription,
        me: &mut PlayerData,
    ) {
        if !autohost {
            return;
        }
        match game_kind {
            GameKind::Myth2 => {
                description.parameters.options |= mandrake_common::game_options::HOST_OBSERVER;
                me.flags |= mandrake_net::lobby::FLAG_NO_TEAM_CHANGE;
            }
            GameKind::Myth3 => {
                description.parameters.options |= crate::net::M3_HOST_OBSERVER;
                me.flags |= mandrake_net::lobby::FLAG_NO_TEAM_CHANGE;
            }
            GameKind::Tfl => {
                me.field_22 = mandrake_net::ours::SERVER_MARK;
            }
        }
    }

    pub(in crate::session) fn host_metaserver_game(
        &mut self,
        name: Text,
        password: Text,
        port: u16,
        room_id: i16,
        autohost: bool,
    ) {
        let settings = self.net_settings_mut();
        if settings.port != port {
            settings.port = port;
            let settings = settings.clone();
            self.requests.push(Request::SaveNetPlayer(settings));
        }
        let mut description = self.build_host_description(&name, &password);
        description.parameters.field_28 = room_id as u16;
        let mut me = self.our_player_data();
        me.net_id = crate::net::HOST_ID;
        Self::apply_autohost_observer_seat(self.game_kind, autohost, &mut description, &mut me);
        let mut lobby = Lobby {
            host: true,
            autohost,
            owner: false,
            local_id: crate::net::HOST_ID,
            players: vec![me.clone()],
            description: description.clone(),
            chat: crate::net::BackLog::default(),
            locked: false,
            can_start: false,
            host_controls: false,
            details: None,
        };
        lobby.refresh();
        self.net = Some(NetGame::new(lobby, password.clone(), None));
        self.net_push(NetRequest::Host {
            port,
            password,
            player: Box::new(me),
            description: Box::new(description),
            autohost,
        });
        self.describe_net_game();
        let mut hoj = match self.host_or_join() {
            NetState::HostOrJoin(h) => h,
            _ => unreachable!(),
        };
        hoj.hosting = true;
        hoj.port = port;
        self.state = State::Net(NetState::HostOrJoin(hoj));
    }

    pub(in crate::session) fn m3_foundation_checksum(&self) -> u32 {
        self.m3_foundation_checksum
            .or_else(|| {
                self.networking
                    .as_ref()
                    .map(|n| n.foundation_checksum)
                    .filter(|&c| c != 0)
            })
            .or_else(|| {
                self.m3
                    .as_deref()
                    .map(crate::m3::M3Game::foundation_checksum)
            })
            .unwrap_or(0)
    }

    pub(in crate::session) fn default_m3_mp_map(&self) -> Option<(FourCC, Vec<u8>)> {
        if let Some(base) = self.catalog.net_mapsets.first() {
            if let Some(entry) = base
                .entries
                .iter()
                .find(|e| e.mesh == crate::m3::M3_DEFAULT_MP_MESH)
            {
                return Some((entry.mesh, entry.name.0.clone()));
            }
            if let Some(entry) = base.entries.iter().find(|e| e.flags & ENTRY_NET_MASK != 0) {
                return Some((entry.mesh, entry.name.0.clone()));
            }
        }
        self.m3
            .as_deref()
            .and_then(crate::m3::M3Game::default_mp_level)
            .map(|l| (l.id, l.name))
    }

    pub(in crate::session) fn host_game(
        &mut self,
        name: Text,
        password: Text,
        port: u16,
        autohost: bool,
    ) {
        let settings = self.net_settings_mut();
        if settings.port != port {
            settings.port = port;
            let settings = settings.clone();
            self.requests.push(Request::SaveNetPlayer(settings));
        }
        let mut description = self.build_host_description(&name, &password);
        let mut me = self.our_player_data();
        me.net_id = crate::net::HOST_ID;
        Self::apply_autohost_observer_seat(self.game_kind, autohost, &mut description, &mut me);
        let mut lobby = Lobby {
            host: true,
            autohost,
            owner: false,
            local_id: crate::net::HOST_ID,
            players: vec![me.clone()],
            description: description.clone(),
            chat: crate::net::BackLog::default(),
            locked: false,
            can_start: false,
            host_controls: false,
            details: None,
        };
        lobby.refresh();
        self.net = Some(NetGame::new(lobby, password.clone(), None));
        self.net_push(NetRequest::Host {
            port,
            password,
            player: Box::new(me),
            description: Box::new(description),
            autohost,
        });
        self.describe_net_game();
        if let State::Net(NetState::HostOrJoin(h)) = &mut self.state {
            h.hosting = true;
            h.port = port;
        }
    }

    pub(in crate::session) fn join_failed(&mut self, reason: JoinFailure, text: Text) {
        tracing::info!(?reason, "session: the join failed");
        self.net_push(NetRequest::Leave);
        self.leave_net_game();
        if self.active_game_is_metaserver() {
            let message = metaserver_join_failure_message(&reason, &text);
            if let Some(ms) = &mut self.metaserver {
                ms.on_join_failed(message);
            }
            self.state = State::MainMenu;
            return;
        }
        self.state = State::Net(NetState::JoinFailed(JoinFailed { reason, text }));
    }
}
