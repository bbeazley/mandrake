use std::time::{Duration, Instant};

use mandrake_common::game_options::COOPERATIVE;
use mandrake_net::endpoint::{Endpoint, Event, HostEvent};
use mandrake_net::game_kind::GameKind;
use mandrake_net::lobby::{ChatTo, code};
use mandrake_net::ours::{Ours, is_bot_record};
use mandrake_rec::writer::NewGameData;
use mandrake_session::net_game::log_host_event;
use mandrake_sim::Simulation;
use tracing::{info, warn};

mod commands;
mod control_dispatch;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use commands::{
    BotCountArg, parse_help_chat_command, parse_map_chat_command, parse_mode_chat_command,
    parse_next_chat_command,
};
pub(crate) use commands::{next_bot_appearance, parse_bot_chat_command};

use crate::autohost::{self, Action, Autohost, Seat};
use crate::control::{self, Control};
use crate::owner::Owner;
use crate::server::{
    AUTOHOST_LINE_WAIT, LATENCY_LOG, LOBBY_POLL, LobbyCarry, LobbyEnd, Server, log_event,
    log_round_trips, metaserver_game_snapshot,
};
use commands::{
    parse_help_chat_command as is_help_chat, parse_map_chat_command as map_chat,
    parse_mode_chat_command as mode_chat, parse_next_chat_command as is_next_chat,
};
use control_dispatch::LobbyControlCtx;

pub const BOT_WELCOME_CHAT: &str = "AI Bots: type .bot 3 (or .bot 3 hard team, .bot 0 to clear).";
pub const BOT_USAGE_CHAT: &str = "Usage: .bot <num> (easy/normal/hard) (team/ffa)";
pub const BOT_READY_UP_AUTOHOST_CHAT: &str =
    "Ready Up! Click Ready to start the 20s Autohost countdown.";
pub const BOT_READY_UP_OWNER_CHAT: &str = "Ready Up!";
pub const LOBBY_HELP_CHAT: &str = "Commands: .bot <num/max> (easy/normal/hard) (team/ffa), .mode <bc/koth/lmoth/stb/ter/ctf/...>, .map <4cc>, .next (or !bot, !mode, !map, !next).";

impl Server {
    pub(crate) fn lobby(
        &mut self,
        endpoint: &mut Endpoint,
        clock: Instant,
        lobby_timeout: Option<Duration>,
        owner: &mut Owner,
        carry: &LobbyCarry,
        refused: &mut Vec<String>,
    ) -> anyhow::Result<LobbyEnd> {
        let vets = &carry.vets;
        let opened = clock.elapsed();
        let policy = self.policy();
        let cooperative = endpoint
            .as_host()
            .is_some_and(|h| h.lobby().description().parameters.options & COOPERATIVE != 0);
        let mut rule = Autohost::new(opened.as_millis() as u64);
        let mut started = false;
        let mut preloaded: Option<(NewGameData, Box<Simulation>)> = None;
        let kind = self.config.kind;
        if carry.start_now {
            let host = endpoint.as_host_mut().expect("a host");
            info!(
                "lobby: Restart: the next game starts at once (vets {} bytes)",
                vets.as_ref().map_or(0, Vec::len)
            );
            match self.start_loaded(host, vets) {
                Ok(loaded) => {
                    preloaded = loaded;
                    started = true;
                }
                Err(why) => refuse_start(host, owner, why, refused),
            }
            endpoint.flush();
        }
        let mut autohost_start: Option<(Vec<i32>, Instant, bool)> = None;
        let mut latencies_logged = Instant::now();
        {
            let host = endpoint.as_host_mut().expect("a host");
            if !carry.start_now {
                if crate::owner::human_count_on_host(host) == 0 {
                    self.bot_fill_max = false;
                    if !host.bot_ids().is_empty() {
                        for id in host.bot_ids() {
                            host.remove_bot(id);
                        }
                        host.set_bot_evict_cap(None);
                        host.set_bot_team_mode(false);
                        self.bot_difficulty = crate::bot::BotDifficulty::Normal;
                    }
                } else {
                    let current_desc = host.lobby().description().clone();
                    crate::owner::reconcile_bots_for_description_with_fill(
                        host,
                        &self.game_dir,
                        &current_desc,
                        &policy,
                        &mut self.bot_fill_max,
                        opened.as_millis() as u64,
                        false,
                    );
                }
            }
        }
        let desc = endpoint
            .as_host()
            .expect("a host")
            .lobby()
            .description()
            .clone();
        self.sync_host_plugins(endpoint, &desc);
        loop {
            let now = clock.elapsed().as_millis() as u64;
            self.update_room_players(endpoint);
            if self.room_should_stop() {
                return Ok(LobbyEnd::Shutdown);
            }
            if lobby_timeout.is_some_and(|t| clock.elapsed() - opened > t) {
                return Ok(LobbyEnd::TimedOut);
            }
            for event in endpoint.poll(now) {
                match event {
                    Event::Configuration {
                        flags: 0,
                        code: code::START,
                        ..
                    } if started && kind == GameKind::Tfl => {
                        return Ok(match endpoint.joiner().tfl_new_game() {
                            Some(Ok(g)) => LobbyEnd::StartTfl(g),
                            other => {
                                let why = format!("no TFL new-game data at the start: {other:?}");
                                warn!(
                                    "lobby: the start is refused, every player is dropped: {why}"
                                );
                                LobbyEnd::Refused(why)
                            }
                        });
                    }
                    Event::Configuration {
                        flags: 0,
                        code: code::START,
                        ..
                    } if started && kind == GameKind::Myth3 => {
                        return Ok(match endpoint.joiner().m3_new_game() {
                            Some(Ok(g)) => LobbyEnd::StartM3(Box::new(g)),
                            other => {
                                let why =
                                    format!("no Myth III new-game data at the start: {other:?}");
                                warn!(
                                    "lobby: the start is refused, every player is dropped: {why}"
                                );
                                LobbyEnd::Refused(why)
                            }
                        });
                    }
                    Event::Configuration {
                        flags: 0,
                        code: code::START,
                        ..
                    } if started => {
                        let game = match endpoint.joiner().new_game_data() {
                            Some(Ok(g)) => g,
                            other => {
                                let why = format!("no new-game data at the start: {other:?}");
                                warn!(
                                    "lobby: the start is refused, every player is dropped: {why}"
                                );
                                return Ok(LobbyEnd::Refused(why));
                            }
                        };
                        endpoint.joiner_mut().new_map();
                        info!("game: starts, seed {:#x}", game.seed());
                        let sim = match preloaded.take() {
                            Some((g, sim)) if g == game => Some(sim),
                            Some(_) => {
                                warn!(
                                    "game: the start's new-game data isn't the one the map was \
                                     loaded from: it is loaded again"
                                );
                                None
                            }
                            None => None,
                        };
                        return Ok(LobbyEnd::Start(game, sim));
                    }
                    Event::Chat { ref chat, .. }
                        if mandrake_net::player_data::until_nul(&chat.name) == autohost::NAME =>
                    {
                        if let Some((_, _, back)) = &mut autohost_start {
                            *back = true;
                        }
                        log_event(&event);
                    }
                    other => log_event(&other),
                }
            }
            let mut meta_dirty = false;
            let mut plugins_dirty = false;
            let host = endpoint.as_host_mut().expect("a host");
            for e in host.take_events() {
                match e {
                    HostEvent::Ours {
                        from,
                        ours: Ours::Game { kind },
                    } => owner.game(from, kind),
                    HostEvent::Ours {
                        from,
                        ours: Ours::Hello { version },
                    } => {
                        let in_lobby = !started
                            && autohost_start.is_none()
                            && !self.ownerless
                            && self.control.is_none();
                        owner.hello(host, from, version, in_lobby, self.config.kind);
                        if owner.id().is_some()
                            && let Some(Action::Say(text)) = rule.abort()
                        {
                            info!("lobby: Autohost: {text}");
                            host.chat_as(autohost::NAME, text.as_bytes());
                        }
                        if let Some(url) = self.config.effective_download_url() {
                            host.send_ours(from, Ours::Downloads(url.as_bytes().to_vec()));
                        }
                    }
                    HostEvent::Ours { from, ours } => {
                        if owner.request_with_bot_fill(
                            host,
                            &self.game_dir,
                            &policy,
                            from,
                            ours,
                            &mut self.bot_fill_max,
                            now,
                        ) {
                            meta_dirty = true;
                            plugins_dirty = true;
                        }
                    }
                    HostEvent::ConfigurationRequest {
                        from,
                        code: code::START,
                        ..
                    } if owner.is(from) && !started => {
                        let kind = self.config.kind;
                        let unready: Vec<u8> = host
                            .topology()
                            .joined()
                            .filter(|p| {
                                p.id != 0
                                    && p.id != u16::from(from)
                                    && !autohost::counts_ready(kind, p.data.ready)
                            })
                            .map(|p| p.id as u8)
                            .collect();
                        if unready.is_empty() {
                            info!(
                                "lobby: the owner's Start (after a game: {}, vets {} bytes)",
                                vets.is_some(),
                                vets.as_ref().map_or(0, Vec::len)
                            );
                            match self.start_loaded(host, vets) {
                                Ok(loaded) => {
                                    preloaded = loaded;
                                    started = true;
                                }
                                Err(why) => refuse_start(host, owner, why, refused),
                            }
                        } else {
                            warn!("lobby: the owner's Start refused: {unready:?} aren't ready");
                        }
                    }
                    HostEvent::Joined { id, .. } => {
                        meta_dirty = true;
                        if !started {
                            self.send_lobby_welcome(host, id);
                            if id != 0 && !host.is_bot(id) && !host.bot_ids().is_empty() {
                                let current_desc = host.lobby().description().clone();
                                crate::owner::reconcile_bots_for_description_with_fill(
                                    host,
                                    &self.game_dir,
                                    &current_desc,
                                    &policy,
                                    &mut self.bot_fill_max,
                                    now,
                                    true,
                                );
                            }
                        }
                        log_host_event("", &e, None);
                    }
                    HostEvent::PlayerChanged { id } => {
                        if !started
                            && id != 0
                            && !host.is_bot(id)
                            && (!host.bot_ids().is_empty() || self.bot_fill_max)
                        {
                            let current_desc = host.lobby().description().clone();
                            if crate::owner::reconcile_bots_for_description_with_fill(
                                host,
                                &self.game_dir,
                                &current_desc,
                                &policy,
                                &mut self.bot_fill_max,
                                now,
                                true,
                            ) {
                                meta_dirty = true;
                            }
                        }
                        log_host_event("", &e, None);
                    }
                    HostEvent::PlayerLeft { id, joined, .. } => {
                        let was_owner = owner.left(id);
                        log_host_event("", &e, None);
                        if was_owner {
                            return Ok(LobbyEnd::OwnerLeft);
                        }
                        if joined {
                            meta_dirty = true;
                            if !started
                                && id != 0
                                && (!host.bot_ids().is_empty() || self.bot_fill_max)
                            {
                                let current_desc = host.lobby().description().clone();
                                crate::owner::reconcile_bots_for_description_with_fill(
                                    host,
                                    &self.game_dir,
                                    &current_desc,
                                    &policy,
                                    &mut self.bot_fill_max,
                                    now,
                                    false,
                                );
                            }
                        }
                    }
                    HostEvent::Chat { from, ref chat } => {
                        if !started
                            && autohost_start.is_none()
                            && let Some(arg) = parse_bot_chat_command(chat)
                        {
                            if let Some(control) = &self.control {
                                // The controller decides who may: it answers with Command::Bots.
                                // Clients whisper .bot to the server, so it goes on whoever it was to.
                                control.chat(from, &chat.text);
                            } else if self.handle_lobby_bot_chat(host, owner, Some(from), &arg, now)
                            {
                                meta_dirty = true;
                            }
                        } else if !started
                            && autohost_start.is_none()
                            && self.control.is_none()
                            && is_help_chat(chat)
                        {
                            self.handle_lobby_help_chat(host, from);
                        } else if !started
                            && autohost_start.is_none()
                            && self.control.is_none()
                            && let Some(arg) = mode_chat(chat)
                        {
                            if self.handle_lobby_mode_chat(host, owner, &mut rule, from, &arg) {
                                meta_dirty = true;
                                plugins_dirty = true;
                            }
                        } else if !started
                            && autohost_start.is_none()
                            && self.control.is_none()
                            && let Some(arg) = map_chat(chat)
                        {
                            if self.handle_lobby_map_chat(host, owner, &mut rule, from, &arg) {
                                meta_dirty = true;
                                plugins_dirty = true;
                            }
                        } else if !started
                            && autohost_start.is_none()
                            && self.control.is_none()
                            && is_next_chat(chat)
                        {
                            if self.handle_lobby_next_chat(host, owner, &mut rule, from) {
                                meta_dirty = true;
                                plugins_dirty = true;
                            }
                        } else {
                            log_host_event("", &e, None);
                            if let Some(control) = &self.control {
                                lobby_chat(control, from, chat);
                            }
                        }
                    }
                    other => log_host_event("", &other, None),
                }
            }
            if !started && crate::owner::human_count_on_host(host) == 0 {
                self.bot_fill_max = false;
                if !host.bot_ids().is_empty() {
                    for bot_id in host.bot_ids() {
                        host.remove_bot(bot_id);
                    }
                    host.set_bot_evict_cap(None);
                    host.set_bot_team_mode(false);
                    self.bot_difficulty = crate::bot::BotDifficulty::Normal;
                    let _ = rule.abort();
                    autohost_start = None;
                    meta_dirty = true;
                }
            }
            if host.bot_ids().is_empty() && host.bot_evict_cap().is_some() {
                host.set_bot_evict_cap(None);
            }
            if self.dispatch_lobby_control_requests(LobbyControlCtx {
                host,
                owner,
                vets,
                now_ms: now,
                started: &mut started,
                preloaded: &mut preloaded,
                meta_dirty: &mut meta_dirty,
                plugins_dirty: &mut plugins_dirty,
            }) {
                return Ok(LobbyEnd::Shutdown);
            }
            let password = !self.config.game.password.is_empty();
            if let Some(control) = &mut self.control {
                let phase = if started { "starting" } else { "lobby" };
                control.update(meta_dirty, || {
                    control::state(host, phase, self.games, password)
                });
            }
            let line_passed_on = autohost_start
                .as_ref()
                .is_some_and(|(_, said, back)| *back || said.elapsed() >= AUTOHOST_LINE_WAIT);
            if line_passed_on && let Some((unready, _, _)) = autohost_start.take() {
                for id in unready {
                    info!("lobby: player {id} isn't ready: removed");
                    host.kick(id as u8);
                }
                match self.start_loaded(host, vets) {
                    Ok(loaded) => {
                        preloaded = loaded;
                        started = true;
                        info!("lobby: Start");
                    }
                    Err(why) => {
                        refuse_start(host, owner, why, refused);
                        rule = Autohost::new(clock.elapsed().as_millis() as u64);
                    }
                }
            } else if owner.id().is_none()
                && !started
                && autohost_start.is_none()
                && self.control.is_none()
            {
                let seats: Vec<Seat> = host
                    .topology()
                    .joined()
                    .map(|p| Seat {
                        id: i32::from(p.id),
                        team: p.data.team,
                        ready: autohost::counts_ready(self.config.kind, p.data.ready),
                        bot: is_bot_record(&p.data),
                    })
                    .collect();
                for action in rule.poll(now, &seats, 0, cooperative) {
                    match action {
                        Action::Say(text) => {
                            info!("lobby: Autohost: {text}");
                            host.chat_as(autohost::NAME, text.as_bytes());
                        }
                        Action::Start { unready } => {
                            autohost_start = Some((unready, Instant::now(), false))
                        }
                    }
                }
            }
            if plugins_dirty {
                let updated_desc = endpoint
                    .as_host()
                    .expect("a host")
                    .lobby()
                    .description()
                    .clone();
                self.sync_host_plugins(endpoint, &updated_desc);
            }
            if let Some(meta) = &mut self.metaserver {
                let (accepting, update) = {
                    let host = endpoint.as_host().expect("a host");
                    let accepting = !started && host.topology().accepting();
                    let update = meta_dirty.then(|| metaserver_game_snapshot(host, owner, &policy));
                    (accepting, update)
                };
                if let Some((desc, locked)) = update {
                    meta.update_game(desc, locked);
                }
                meta.poll(Some(endpoint), accepting);
            }
            endpoint.flush();
            if latencies_logged.elapsed() >= LATENCY_LOG {
                latencies_logged = Instant::now();
                log_round_trips(endpoint);
            }
            endpoint.wait(LOBBY_POLL);
        }
    }

    fn send_lobby_welcome(&self, host: &mut mandrake_net::endpoint::Host, id: u8) {
        if id == 0 || host.is_bot(id) {
            return;
        }
        let to = ChatTo::Player(u16::from(id));
        if let Some(invite) = &self.room_invite {
            let line = invite.chat_line();
            info!("lobby: room invite to player {id}: {line}");
            host.chat_as_to(crate::owner::SERVER_NAME, to, line.as_bytes());
        }
        if crate::owner::bots_supported_for_kind(self.config.kind) {
            host.chat_as_to(crate::owner::SERVER_NAME, to, BOT_WELCOME_CHAT.as_bytes());
        }
        if let Some(msg) = &self.config.lobby_message {
            let encoded = mandrake_rec::mac_roman::encode(msg);
            host.chat_as_to(crate::owner::SERVER_NAME, to, &encoded);
        }
    }
}

pub(super) fn unready_players(host: &mandrake_net::endpoint::Host, kind: GameKind) -> Vec<u8> {
    host.topology()
        .joined()
        .filter(|p| p.id != 0 && !autohost::counts_ready(kind, p.data.ready))
        .map(|p| p.id as u8)
        .collect()
}

/// Passes on what a player says to everyone; whispers and team chat stay the players' own.
pub(crate) fn lobby_chat(control: &Control, from: u8, chat: &mandrake_net::wire::Chat) {
    if chat.words[5] == mandrake_net::lobby::chat::ALL {
        control.chat(from, &chat.text);
    }
}

fn refuse_start(
    host: &mut mandrake_net::endpoint::Host,
    owner: &Owner,
    why: String,
    refused: &mut Vec<String>,
) {
    warn!("lobby: the start is refused, the players stay in the lobby: {why}");
    const LINE: &[u8] = b"Cannot start: the map doesn't load on the server.";
    match owner.id() {
        Some(id) => host.chat_as_to(
            crate::owner::SERVER_NAME,
            mandrake_net::lobby::ChatTo::Player(u16::from(id)),
            LINE,
        ),
        None => host.chat_as(autohost::NAME, LINE),
    }
    refused.push(why);
}
