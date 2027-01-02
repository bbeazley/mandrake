mod connect_host;
mod match_lifecycle;
mod metaserver_bridge;
mod plugins;
mod setup_actions;
mod wire_events;

use mandrake_common::FourCC;
use mandrake_common::game_options;

use super::{Session, State};
use crate::action::{Action, GameEvent};
use crate::net::{
    GameDescription, GameKind, GameOptions, HostOrJoin, JoinFailed, JoinFailure, Joining, Lobby,
    LobbyScreen, NetNotice, NetPlayer, NetPostgame, NetProtocol, NetScreen, PlayerData, Plugin,
    PluginDownload,
};
use crate::report::PostgameReport;
use crate::text::Text;
use mandrake_rec::header::MonsterInitializer;

#[derive(Debug)]
pub(in crate::session) enum LobbyView {
    Lobby,
    MissingPlugins(Vec<Plugin>),
    Downloading(PluginDownload),
    LobbyFailed(JoinFailed),
    GameOptions(Box<GameOptions>),
    EndBarrier,
    Postgame(NetPostgame),
}

#[derive(Debug)]
pub(super) enum NetState {
    Player(NetPlayer),
    Protocol(NetProtocol, NetPlayer),
    HostOrJoin(HostOrJoin),
    Joining(Joining, Box<JoinWait>),
    JoinFailed(JoinFailed),
    Active(Box<NetGame>, LobbyView),
    Notice(NetNotice),
}

pub(super) const NETWORK_SAVE_NAME: &[u8] = b"Network Save Game";

pub(super) const OPTION_COOP_NARRATION: u32 = game_options::COOPERATIVE | game_options::NARRATION;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NetEpilogue {
    pub(super) originator: bool,
    pub(super) waiting: bool,
    pub(super) undrawn: Option<bool>,
    pub(super) hidden: bool,
}

impl NetEpilogue {
    pub(super) fn hidden(&self) -> bool {
        self.hidden
    }
}

#[derive(Debug, Default)]
pub(super) struct JoinWait {
    pub(super) players: Vec<PlayerData>,
    pub(super) description: Option<GameDescription>,
    pub(super) owner: bool,
    pub(super) downloads: Option<Text>,
}

#[derive(Debug)]
pub(super) struct NetGame {
    pub(super) lobby: Lobby,
    pub(super) loaded: bool,
    pub(super) report: PostgameReport,
    pub(super) end_synced: bool,
    pub(super) host_lost: bool,
    pub(super) password: Text,
    pub(super) latencies: Vec<(i32, u16)>,
    pub(super) veterans: Option<Vec<MonsterInitializer>>,
    pub(super) replies: crate::net::BackLog,
    pub(super) forced_end: i16,
    pub(super) game_over: bool,
    pub(super) start_heard: bool,
    pub(super) next_map: Option<FourCC>,
    pub(super) next_map_name: Option<Text>,
    pub(super) end_code: i16,
    pub(super) download_url: Option<Text>,
    pub(super) download_tried: Vec<Plugin>,
    pub(super) disconnected: bool,
    pub(super) barrier_waiting: Option<Text>,
    pub(super) saved_game: Option<crate::net::NetSavedGame>,
    pub(super) save_allowed: bool,
    pub(super) restoring: Option<crate::screen::Restoring>,
}

impl NetGame {
    pub(super) fn new(lobby: Lobby, password: Text, download_url: Option<Text>) -> Self {
        Self {
            lobby,
            loaded: false,
            report: PostgameReport::default(),
            end_synced: false,
            host_lost: false,
            password,
            latencies: Vec::new(),
            veterans: None,
            replies: Default::default(),
            forced_end: 0,
            game_over: false,
            start_heard: false,
            next_map: None,
            next_map_name: None,
            end_code: 0,
            download_url,
            download_tried: Vec::new(),
            disconnected: false,
            barrier_waiting: None,
            saved_game: None,
            save_allowed: false,
            restoring: None,
        }
    }

    pub(super) fn lobby_screen(&self, show_ping: bool) -> LobbyScreen<'_> {
        LobbyScreen {
            lobby: &self.lobby,
            latencies: &self.latencies,
            replies: &self.replies,
            show_ping,
        }
    }

    pub(super) fn restoring(&self) -> Option<&crate::screen::Restoring> {
        self.restoring.as_ref()
    }

    pub(super) fn save_allowed(&self) -> bool {
        self.save_allowed
    }

    pub(super) fn game_over(&self) -> bool {
        self.game_over
    }

    pub(super) fn owner(&self) -> bool {
        self.lobby.owner
    }
}

pub(super) fn screen<'a>(state: &'a NetState, show_ping: bool) -> NetScreen<'a> {
    match state {
        NetState::Player(s) => NetScreen::Player(s),
        NetState::Protocol(s, _) => NetScreen::Protocol(s),
        NetState::HostOrJoin(s) => NetScreen::HostOrJoin(s),
        NetState::Joining(s, _) => NetScreen::Joining(s),
        NetState::JoinFailed(s) => NetScreen::JoinFailed(s),
        NetState::Active(net, view) => match view {
            LobbyView::Lobby => NetScreen::Lobby(net.lobby_screen(show_ping)),
            LobbyView::MissingPlugins(plugins) => {
                NetScreen::MissingPlugins(net.lobby_screen(show_ping), plugins)
            }
            LobbyView::Downloading(download) => {
                NetScreen::Downloading(net.lobby_screen(show_ping), download)
            }
            LobbyView::LobbyFailed(failed) => {
                NetScreen::LobbyFailed(net.lobby_screen(show_ping), failed)
            }
            LobbyView::GameOptions(s) => NetScreen::GameOptions(s),
            LobbyView::EndBarrier => NetScreen::EndBarrier {
                waiting: net.barrier_waiting.as_ref(),
            },
            LobbyView::Postgame(s) => NetScreen::Postgame(s, net.lobby_screen(show_ping)),
        },
        NetState::Notice(n) => NetScreen::Notice(*n),
    }
}

pub(super) fn name(state: &NetState) -> &'static str {
    match state {
        NetState::Player(_) => "net player",
        NetState::Protocol(..) => "net protocol",
        NetState::HostOrJoin(_) => "host or join",
        NetState::Joining(..) => "joining",
        NetState::JoinFailed(_) => "join failed",
        NetState::Active(_, view) => match view {
            LobbyView::Lobby => "lobby",
            LobbyView::MissingPlugins(_) => "missing plugins",
            LobbyView::Downloading(_) => "downloading plugins",
            LobbyView::LobbyFailed(_) => "lobby join failed",
            LobbyView::GameOptions(_) => "game options",
            LobbyView::EndBarrier => "end barrier",
            LobbyView::Postgame(_) => "net postgame",
        },
        NetState::Notice(_) => "net notice",
    }
}

pub(super) fn metaserver_join_failure_message(reason: &JoinFailure, text: &Text) -> Text {
    match reason {
        JoinFailure::Denied(msg) if !msg.0.is_empty() => msg.clone(),
        JoinFailure::Denied(_) => Text(b"Join game denied.".to_vec()),
        JoinFailure::TimedOut | JoinFailure::Unreachable(_) | JoinFailure::HostLost => {
            Text(b"Game timed out waiting to join.".to_vec())
        }
        JoinFailure::Cancelled => Text(b"User cancelled.".to_vec()),
        JoinFailure::InProgress => Text(b"That game is already in progress.".to_vec()),
        JoinFailure::InvalidGame if !text.0.is_empty() => text.clone(),
        JoinFailure::InvalidGame => Text(b"Unable to join that game.".to_vec()),
    }
}

pub(super) fn back_log_notices(kind: GameKind) -> bool {
    kind != GameKind::Tfl
}

impl Session {
    pub(in crate::session) fn net_game(&self) -> Option<&NetGame> {
        match &self.state {
            State::Net(NetState::Active(net, _)) => Some(net),
            _ => self.net.as_ref(),
        }
    }

    pub(in crate::session) fn net_game_mut(&mut self) -> Option<&mut NetGame> {
        match &mut self.state {
            State::Net(NetState::Active(net, _)) => Some(net),
            _ => self.net.as_mut(),
        }
    }

    pub(super) fn set_lobby_view(&mut self, view: LobbyView) {
        if let State::Net(NetState::Active(_, current)) = &mut self.state {
            *current = view;
        } else if let Some(net) = self.net.take() {
            self.state = State::Net(NetState::Active(Box::new(net), view));
        }
    }

    pub(super) fn park_net_game_for_match(&mut self) {
        if matches!(self.state, State::Net(NetState::Active(..)))
            && let State::Net(NetState::Active(net, _)) =
                std::mem::replace(&mut self.state, State::MainMenu)
        {
            self.net = Some(*net);
        }
    }

    pub(in crate::session) fn subgame_networked(&self, action: Option<&Action>) -> bool {
        self.net_game().is_some()
            || matches!(self.state, State::Net(_))
            || (matches!(self.state, State::MainMenu)
                && matches!(
                    action,
                    Some(Action::Multiplayer | Action::JoinByAddress { .. })
                ))
    }

    pub(in crate::session) fn subgame_after_network<F: super::solo_flow::SoloFlow>(&mut self) {
        if self.net_game().is_none() && matches!(self.state, State::MainMenu) {
            self.solo_back_to_menu::<F>();
        }
    }

    pub(in crate::session) fn dispatch_subgame_net_action<F: super::solo_flow::SoloFlow>(
        &mut self,
        action: Action,
    ) -> Option<Action> {
        if self.subgame_networked(Some(&action)) {
            self.myth2_act(action);
            self.subgame_after_network::<F>();
            None
        } else {
            Some(action)
        }
    }

    pub(in crate::session) fn dispatch_subgame_net_event<F: super::solo_flow::SoloFlow>(
        &mut self,
        event: GameEvent,
    ) -> Option<GameEvent> {
        if matches!(event, GameEvent::Net(_)) || self.subgame_networked(None) {
            self.myth2_game_event(event);
            self.subgame_after_network::<F>();
            None
        } else {
            Some(event)
        }
    }
}
