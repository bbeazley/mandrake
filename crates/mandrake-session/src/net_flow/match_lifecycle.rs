use mandrake_common::FourCC;
use mandrake_common::game_options;
use mandrake_net::game_description::new_game_data;
use mandrake_rec::header::MonsterInitializer;

use super::{LobbyView, NetEpilogue, NetState, OPTION_COOP_NARRATION, back_log_notices};
use crate::Loading;
use crate::action::{Action, GameEvent, GameStart, LevelStart, Request};
use crate::net::{
    ChatLine, ChatTo, FORCED_RESTART, GAME_OVER, GAME_STARTED, GameKind, NetGameStart, NetNotice,
    NetPostgame, NetRequest, PlayerData, game_plugins, may_change_options,
};
use crate::report::PostgameReport;
use crate::session::{GameSetup, Session, State};
use crate::text::Text;

impl Session {
    pub(in crate::session) fn start_net_load(&mut self) {
        self.start_net_load_from(None);
    }

    pub(in crate::session) fn start_net_load_from(&mut self, midgame: Option<Vec<u8>>) {
        let Some(net) = self.net_game_mut() else {
            return;
        };
        let lobby = &net.lobby;
        let players: Vec<PlayerData> = lobby
            .players
            .iter()
            .map(|p| PlayerData {
                ready: 1,
                ..p.clone()
            })
            .collect();
        let kind = GameKind::of(&lobby.description);
        let built = match (kind, &midgame) {
            (GameKind::Myth2, Some(start)) => Ok((
                mandrake_net::game_description::midgame_new_game_data(
                    &lobby.description,
                    start,
                    &lobby.players,
                ),
                None,
                None,
            )),
            (GameKind::Myth2, None) => new_game_data(&lobby.description, &players, lobby.local_id)
                .map(|data| (data, None, None)),
            (GameKind::Tfl, _) => {
                mandrake_net::tfl::new_game(&lobby.description, &players, lobby.local_id).map(
                    |tfl| {
                        (
                            mandrake_rec::writer::NewGameData(Vec::new()),
                            Some(tfl),
                            None,
                        )
                    },
                )
            }
            (GameKind::Myth3, _) => {
                mandrake_net::m3::new_game(&lobby.description, &players, lobby.local_id).map(|m3| {
                    (
                        mandrake_rec::writer::NewGameData(Vec::new()),
                        None,
                        Some(Box::new(m3)),
                    )
                })
            }
        };
        let (new_game_data, tfl, m3) = match built {
            Ok(built) => built,
            Err(error) => {
                tracing::error!(?error, "session: no new-game data for the network game");
                return;
            }
        };
        let parameters = &lobby.description.parameters;
        let mesh = FourCC(parameters.mesh);
        let difficulty = parameters.difficulty;
        let options = parameters.options;
        let plugins = game_plugins(&lobby.description);
        let plugin_checksums: Vec<i32> = lobby
            .description
            .plugins
            .0
            .iter()
            .rev()
            .map(|p| p.checksum as i32)
            .collect();
        let player_metaserver_ids: Vec<u32> = lobby
            .players
            .iter()
            .filter(|p| {
                !mandrake_net::ours::is_bot_record(p) && p.metaserver != 0 && p.metaserver_id >= 0
            })
            .map(|p| p.metaserver_id as u32)
            .collect();
        let meta_desc = lobby.description.clone();
        let meta_locked = lobby.metaserver_locked();
        let start = NetGameStart {
            new_game_data,
            local_id: lobby.local_id,
            host: lobby.host,
            kind,
            tfl,
            m3,
        };
        let restarted = net.forced_end == FORCED_RESTART;
        net.loaded = false;
        net.end_synced = false;
        net.host_lost = false;
        net.barrier_waiting = None;
        net.forced_end = 0;
        net.game_over = false;
        net.save_allowed = false;
        net.restoring = None;
        net.start_heard = false;
        net.next_map = None;
        net.next_map_name = None;
        net.end_code = 0;
        let plugin_checksum = self.plugin_checksum_for_mesh(mesh, plugin_checksums, &plugins);
        self.game = GameSetup {
            mesh: Some(mesh),
            plugin_checksum,
            difficulty,
            plugins,
            film: None,
            restore: false,
            start: LevelStart::NewGame,
            net: Some(start.clone()),
            ..GameSetup::default()
        };
        let load = GameStart {
            start: LevelStart::NewGame,
            mesh,
            difficulty,
            plugins: self.game.plugins.clone(),
            veterans: Vec::new(),
            reset_rankings: false,
            gameplay: crate::screen::SoloGameplayOption::Default,
            film: None,
            restore: false,
            net: Some(start),
        };
        if let Some(ms) = &mut self.metaserver {
            ms.on_game_starting(&meta_desc, meta_locked, player_metaserver_ids);
        }
        self.park_net_game_for_match();
        if kind == GameKind::Myth2
            && options & OPTION_COOP_NARRATION == OPTION_COOP_NARRATION
            && !restarted
            && midgame.is_none()
        {
            tracing::info!("session: the network game's prologue");
            self.net_load = Some(load);
            self.enter_level();
            return;
        }
        self.requests.push(Request::LoadGame(load));
        self.state = State::Loading(Loading::default());
    }

    pub(in crate::session) fn net_game_event(&mut self, event: GameEvent) -> Option<GameEvent> {
        let event = match event {
            GameEvent::Net(event) => {
                self.net_event(event);
                return None;
            }
            event => event,
        };
        let Some(net) = &mut self.net else {
            return Some(event);
        };
        match (&self.state, event) {
            (State::Loading(_), GameEvent::Loaded) if net.host_lost => {
                net.loaded = true;
                self.endi_disconnected();
            }
            (State::Loading(_), GameEvent::Loaded) => {
                net.loaded = true;
                self.net_push(NetRequest::Loaded);
            }
            (State::Loading(_), GameEvent::LoadFailed(error)) => {
                tracing::error!(%error, "session: the network game's map didn't load");
                self.net_push(NetRequest::Leave);
                self.leave_net_game();
                if !self.finish_net_game_return() {
                    self.state = State::Net(NetState::Notice(NetNotice::LoadFailed));
                }
            }
            (State::Playing(_), GameEvent::MapOver { report, veterans }) => {
                net.end_code = report.end_code;
                net.report = report;
                net.veterans = Some(veterans);
                if !net.host_lost && self.open_net_epilogue() {
                    return None;
                }
                self.end_network_game();
            }
            (_, event) => return Some(event),
        }
        None
    }

    pub(in crate::session) fn open_net_epilogue(&mut self) -> bool {
        let Some(net) = &self.net else {
            return false;
        };
        let description = &net.lobby.description;
        let p = &description.parameters;
        if GameKind::of(description) != GameKind::Myth2 || net.forced_end == FORCED_RESTART {
            return false;
        }
        if p.options & OPTION_COOP_NARRATION != OPTION_COOP_NARRATION {
            if p.options & game_options::COOPERATIVE != 0 && net.forced_end == 0 {
                self.mark_next_level_visited();
            }
            return false;
        }
        let host = net.lobby.host;
        let report = net.report.clone();
        let mesh = FourCC(p.mesh);
        let build = net
            .lobby
            .players
            .iter()
            .map(|p| p.build as i16)
            .min()
            .unwrap_or(-1);
        let gameplay = crate::films::compute_gameplay_version(p.options, p.version as i32, build);
        let old_gameplay = i32::from(gameplay) <= game_options::GAMEPLAY_1_8_4;
        let forced = net.forced_end != 0;
        let rule = crate::rules::postgame(self.level_in_game(mesh), report.end_code, false);
        let (mut choice, art) = match rule {
            crate::rules::PostgameRule::Dialog(choice) => (choice, true),
            crate::rules::PostgameRule::Undrawn(choice) => (choice, false),
            _ => return false,
        };
        let undrawn = (forced || old_gameplay || !art).then_some(choice.won);
        if !host {
            choice.exits.next = false;
            choice.exits.restart = false;
            choice.exits.skip = false;
        }
        tracing::info!(
            end_code = report.end_code,
            host,
            ?undrawn,
            "session: the network game's epilogue"
        );
        self.open_postgame(
            report,
            choice,
            Some(NetEpilogue {
                originator: host,
                waiting: false,
                undrawn,
                hidden: undrawn.is_some(),
            }),
        );
        self.net_epilogue_opened();
        true
    }

    pub(in crate::session) fn mark_next_level_visited(&mut self) {
        let Some(net) = &self.net else {
            return;
        };
        if net.end_code != 1 {
            return;
        }
        let mesh = FourCC(net.lobby.description.parameters.mesh);
        let Some(level) = self.level_in_game(mesh) else {
            return;
        };
        if let Some(next) = level.next {
            let checksum = self
                .level_in_game(next)
                .map_or(level.plugin_checksum, |l| l.plugin_checksum);
            self.progress_changed |= self.progress.mark_visited(next, checksum);
        }
    }

    pub(in crate::session) fn net_epilogue_act(&mut self, action: Action) -> Option<Action> {
        let State::Postgame(after) = &mut self.state else {
            return Some(action);
        };
        let Some(epilogue) = after.network.as_mut() else {
            return Some(action);
        };
        if after.screen.save_film.is_some() {
            return Some(action);
        }
        let exits = &after.screen.exits;
        let kind = match action {
            Action::NextLevel if exits.next => 2,
            Action::SkipLevel if exits.skip => 2,
            Action::RestartLevel if exits.restart => FORCED_RESTART,
            Action::QuitToMenu if epilogue.originator => 2,
            Action::QuitToMenu => {
                if epilogue.waiting {
                    return None;
                }
                tracing::info!("session: the epilogue's Quit: no next level");
                if let Some(net) = &mut self.net {
                    net.end_code = 0;
                }
                self.end_network_game();
                return None;
            }
            Action::NextLevel
            | Action::SkipLevel
            | Action::RestartLevel
            | Action::LastSavedGame => {
                tracing::debug!(?action, "session: not in this epilogue");
                return None;
            }
            action => return Some(action),
        };
        if std::mem::replace(&mut epilogue.waiting, true) {
            return None;
        }
        tracing::info!(kind, "session: the epilogue forces the network's end");
        self.net_push(NetRequest::ForceEnd(kind));
        None
    }

    pub(in crate::session) fn net_epilogue_opened(&mut self) {
        let State::Postgame(after) = &mut self.state else {
            return;
        };
        let Some(epilogue) = after.network.as_mut() else {
            return;
        };
        if self.net.as_ref().is_some_and(|n| n.forced_end != 0) {
            self.end_network_game();
            return;
        }
        match epilogue.undrawn.take() {
            Some(true) => {
                epilogue.waiting = true;
                tracing::info!("session: the epilogue's default item, Next Level: the forced end");
                self.net_push(NetRequest::ForceEnd(2));
            }
            Some(false) => {
                tracing::info!("session: the epilogue's default item: no save, it goes on");
                self.end_network_game();
            }
            None => {}
        }
    }

    pub(in crate::session) fn end_network_game(&mut self) {
        let next_choice = self.net.as_ref().and_then(|net| {
            if GameKind::of(&net.lobby.description) == GameKind::Myth2
                && (1..=2).contains(&net.end_code)
            {
                let mesh = FourCC(net.lobby.description.parameters.mesh);
                let next = self
                    .level_in_game(mesh)
                    .and_then(|l| {
                        if net.end_code == 1 {
                            l.next
                        } else {
                            l.alternate
                        }
                    })
                    .filter(|&n| n != mesh)?;
                let name = self.level_in_game(next).map(|l| l.title.clone());
                Some((next, name))
            } else if GameKind::of(&net.lobby.description) == GameKind::Myth3
                && net.end_code == 1
                && net.lobby.description.parameters.options & game_options::COOPERATIVE != 0
            {
                let m3 = self.m3.as_deref()?;
                let mesh = FourCC(net.lobby.description.parameters.mesh);
                let next = crate::m3::level_header(&m3.archive, mesh)?
                    .next_mesh
                    .filter(|&n| n != mesh)?;
                let name = crate::m3::level_header(&m3.archive, next)
                    .map(|h| Text(crate::m3::level_name(&m3.archive, next, &h)));
                Some((next, name))
            } else {
                None
            }
        });
        let Some(net) = self.net_game_mut() else {
            return;
        };
        if let Some((next, name)) = next_choice {
            tracing::info!(%next, "session: the co-op game's next level");
            net.next_map = Some(next);
            net.next_map_name = name;
        }
        let synced = std::mem::take(&mut net.end_synced);
        let host_lost = net.host_lost;
        if let Some(ms) = &mut self.metaserver {
            ms.on_game_map_over();
        }
        self.net_push(NetRequest::MapOver);
        self.set_lobby_view(LobbyView::EndBarrier);
        if host_lost && synced {
            tracing::info!("session: the host left after the end barrier: the main menu");
            self.host_lost_in_endi();
        } else if synced || host_lost {
            self.end_barrier_done();
        }
    }

    pub(in crate::session) fn take_next_map(&mut self) {
        let Some(net) = self.net_game_mut() else {
            return;
        };
        let Some(mesh) = net.next_map.take() else {
            return;
        };
        tracing::info!(%mesh, "session: the next level");
        net.lobby.description.parameters.mesh = mesh.0;
        if let Some(name) = net.next_map_name.take() {
            net.lobby.description.map_name = name.0;
        }
        let had_save =
            net.saved_game.take().is_some() || net.lobby.description.parameters.flags & 1 != 0;
        if had_save {
            net.lobby.description.parameters.flags &= !1;
        }
        net.lobby.refresh();
        let host_description = net.lobby.host.then(|| net.lobby.description.clone());
        if let Some(description) = host_description {
            if had_save {
                self.net_push(NetRequest::NetSave(None));
            }
            self.net_push(NetRequest::Description(Box::new(description)));
        }
        self.describe_net_game();
        self.sync_metaserver_hosted_game();
    }

    pub(in crate::session) fn chat_command(&mut self, command: crate::chat_commands::DotCommand) {
        use crate::chat_commands::{self as dot, DotCommand, LoadRefused};
        if command == DotCommand::Ping {
            self.show_ping = !self.show_ping;
            return;
        }
        let local = self.local_plugins();
        let Some(net) = self.net_game_mut() else {
            return;
        };
        let options = net.lobby.description.parameters.options;
        let table = net.veterans.as_deref().unwrap_or_default();
        let is_host = net.lobby.host;
        let on_mandrake_host = net.lobby.players.iter().any(|p| {
            p.net_id == crate::net::HOST_ID && mandrake_net::ours::is_mandrake_host_record(p)
        }) || net.lobby.players.iter().any(crate::net::is_our_server);
        let lines = match &command {
            DotCommand::Vets => vec![dot::vets_line(is_host, options, table.len()).to_vec()],
            DotCommand::SaveVets(name) => {
                let request = NetRequest::SaveVeterans {
                    name: name.clone(),
                    table: mandrake_rec::writer::initializer_block(table),
                };
                self.net_push(request);
                return;
            }
            DotCommand::LoadVets(name) if !is_host || options & game_options::COOPERATIVE == 0 => {
                vec![dot::load_line(&name.0, Err(LoadRefused::NotCoopHost))]
            }
            DotCommand::LoadVets(name) => {
                self.net_push(NetRequest::LoadVeterans { name: name.clone() });
                return;
            }
            DotCommand::Bot(line) => {
                if is_host {
                    self.net_push(NetRequest::HostCommand(line.clone()));
                    return;
                }
                if on_mandrake_host {
                    self.requests
                        .push(Request::NetChatTo(ChatTo::Player(0), line.clone()));
                    return;
                }
                vec![dot::BOTS_DEDICATED_ONLY.to_vec()]
            }
            DotCommand::Server(line) => {
                if is_host {
                    self.net_push(NetRequest::HostCommand(line.clone()));
                } else if on_mandrake_host {
                    self.requests
                        .push(Request::NetChatTo(ChatTo::Player(0), line.clone()));
                }
                return;
            }
            DotCommand::Help => {
                let lines = dot::lines(&command, &net.lobby, &local);
                if is_host {
                    self.net_push(NetRequest::HostCommand(Text(b".help".to_vec())));
                } else if on_mandrake_host {
                    self.requests.push(Request::NetChatTo(
                        ChatTo::Player(0),
                        Text(b".help".to_vec()),
                    ));
                }
                lines
            }
            command => dot::lines(command, &net.lobby, &local),
        };
        for line in lines {
            self.chat_reply(&line);
        }
        tracing::info!(?command, "session: a chat dot command");
    }

    pub(in crate::session) fn chat_reply(&mut self, line: &[u8]) {
        if let Some(net) = self.net_game_mut() {
            net.replies.push(ChatLine::notice(line));
        }
    }

    pub(in crate::session) fn veterans_loaded(
        &mut self,
        name: &Text,
        table: Option<Vec<MonsterInitializer>>,
    ) {
        use crate::chat_commands::{self as dot, LoadRefused};

        let Some(net) = self.net_game_mut() else {
            return;
        };
        let Some(table) = table else {
            self.chat_reply(&dot::load_line(&name.0, Err(LoadRefused::Unreadable)));
            return;
        };
        tracing::info!(veterans = table.len(), "session: .loadvets");
        net.veterans = Some(table);
        let both = game_options::VETERANS | game_options::CARRY_VETERANS;
        let description = if net.lobby.description.parameters.options & both != both {
            net.lobby.description.parameters.options |= both;
            net.lobby.refresh();
            Some(net.lobby.description.clone())
        } else {
            None
        };
        if let Some(description) = description {
            self.net_push(NetRequest::Description(Box::new(description)));
        }
        self.chat_reply(&dot::load_line(&name.0, Ok(())));
    }

    pub(in crate::session) fn start_net_game(&mut self) {
        let vets = self
            .net_game()
            .and_then(|n| n.veterans.as_deref())
            .map(mandrake_rec::writer::initializer_block);
        self.net_push(NetRequest::Start { vets });
    }

    pub(in crate::session) fn end_barrier_done(&mut self) {
        let game_kind = self.game_kind;
        let Some(net) = self.net_game_mut() else {
            return;
        };
        if net.forced_end == FORCED_RESTART {
            tracing::info!("session: Restart: the next game starts");
            let heard = std::mem::take(&mut net.start_heard);
            let host = net.lobby.host;
            net.report = PostgameReport::default();
            self.set_lobby_view(LobbyView::Lobby);
            self.take_next_map();
            if host {
                self.start_net_game();
            } else if heard {
                self.start_net_load();
            }
            return;
        }
        if back_log_notices(game_kind) {
            net.lobby.chat.push(ChatLine::notice(GAME_OVER));
        }
        let postgame = NetPostgame {
            report: std::mem::take(&mut net.report),
            can_restart: may_change_options(&net.lobby),
            can_chat: true,
        };
        self.set_lobby_view(LobbyView::Postgame(postgame));
    }

    pub(in crate::session) fn host_lost_in_endi(&mut self) {
        self.net_push(NetRequest::Leave);
        self.leave_net_game();
        if !self.finish_net_game_return() {
            self.state = State::MainMenu;
        }
    }

    pub(in crate::session) fn endi_disconnected(&mut self) {
        tracing::info!("session: the host left in the load: endi, disconnected");
        self.net_push(NetRequest::Standings);
        self.requests.push(Request::DropGame);
        self.net_push(NetRequest::Leave);
        let game_kind = self.game_kind;
        if let Some(net) = self.net_game_mut() {
            net.disconnected = true;
            net.report = PostgameReport::default();
            net.latencies = net.lobby.players.iter().map(|p| (p.net_id, 0)).collect();
            if back_log_notices(game_kind) {
                net.lobby.chat.push(ChatLine::notice(GAME_STARTED));
                net.lobby.chat.push(ChatLine::notice(GAME_OVER));
            }
        }
        self.set_lobby_view(LobbyView::Postgame(NetPostgame {
            report: PostgameReport::default(),
            can_restart: false,
            can_chat: false,
        }));
    }
}
