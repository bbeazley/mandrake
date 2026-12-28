use std::path::{Path, PathBuf};
use std::time::Duration;

use mandrake_host::{
    AUTOHOST_RESTART, Autohost, AutohostAction, BOT_WELCOME_CHAT, CLIENT_HOST_WELCOME_CHAT,
    CommandPermission, HostCommandContext, HostTextCommand, PluginResolutionMode, Policy,
    PolicyKind, PostgameAction, PostgameAutohost, SERVER_NAME, autohost, boot_player_or_bot,
    bots_supported_for_kind, handle_host_command, parse_bot_chat_command,
    reconcile_bots_for_description, sync_host_endpoint_peer_plugins, validate_lobby_description,
};
use mandrake_net::endpoint::{Endpoint, Host, HostEvent};
use mandrake_net::game_description::GameDescription;
use mandrake_net::game_kind::GameKind;
use mandrake_net::lobby::ChatTo;
use mandrake_net::plugin_transfer::HostPluginHashCache;
use mandrake_session::Text;
use mandrake_session::net::{NetEvent, NetRequest};
use mandrake_session::net_game::{NetLoop, log_host_event};
use tracing::{info, warn};

pub use mandrake_bot::BotDifficulty;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostPhase {
    Lobby,
    Starting,
    InGame,
    Ending,
    Postgame,
}

#[derive(Debug, Clone)]
pub(crate) struct MatchBotConfig {
    pub(crate) game_dir: PathBuf,
    pub(crate) difficulty: BotDifficulty,
    pub(crate) bot_params: Option<PathBuf>,
    pub(crate) bot_policy: Option<PathBuf>,
}

pub(crate) struct ClientHostRuntime {
    game_dir: PathBuf,
    policy: Policy,
    autohost: bool,
    bot_difficulty: BotDifficulty,
    bot_fill_max: bool,
    bot_params: Option<PathBuf>,
    bot_policy: Option<PathBuf>,
    allow_peer_uploads: bool,
    peer_hash_cache: HostPluginHashCache,
    lobby_autohost: Autohost,
    postgame_autohost: PostgameAutohost,
    postgame_restart_delay: Duration,
    phase: HostPhase,
    after_game: bool,
    carried_vets: Option<Vec<u8>>,
}

impl ClientHostRuntime {
    pub(crate) fn new(
        game_dir: PathBuf,
        policy: Policy,
        autohost: bool,
        bot_params: Option<PathBuf>,
        bot_policy: Option<PathBuf>,
        allow_peer_uploads: bool,
        now_ms: u64,
    ) -> Self {
        Self {
            game_dir,
            policy,
            autohost,
            bot_difficulty: BotDifficulty::Normal,
            bot_fill_max: false,
            bot_params,
            bot_policy,
            allow_peer_uploads,
            peer_hash_cache: HostPluginHashCache::default(),
            lobby_autohost: Autohost::new(now_ms),
            postgame_autohost: PostgameAutohost::inactive(),
            postgame_restart_delay: AUTOHOST_RESTART,
            phase: HostPhase::Lobby,
            after_game: false,
            carried_vets: None,
        }
    }

    pub(crate) fn match_bot_config(&self) -> MatchBotConfig {
        MatchBotConfig {
            game_dir: self.game_dir.clone(),
            difficulty: self.bot_difficulty,
            bot_params: self.bot_params.clone(),
            bot_policy: self.bot_policy.clone(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn autohost(&self) -> bool {
        self.autohost
    }

    #[allow(dead_code)]
    pub(crate) fn bot_difficulty(&self) -> BotDifficulty {
        self.bot_difficulty
    }

    #[allow(dead_code)]
    pub(crate) fn bot_fill_max(&self) -> bool {
        self.bot_fill_max
    }

    #[allow(dead_code)]
    pub(crate) fn phase(&self) -> HostPhase {
        self.phase
    }

    pub(crate) fn set_allow_peer_uploads(&mut self, allow: bool) {
        self.allow_peer_uploads = allow;
    }

    #[allow(dead_code)]
    pub(crate) fn set_postgame_restart_delay(&mut self, delay: Duration) {
        self.postgame_restart_delay = delay;
    }

    pub(crate) fn set_carried_vets(&mut self, vets: Option<Vec<u8>>) {
        self.carried_vets = vets;
    }

    pub(crate) fn on_host_opened(
        &mut self,
        endpoint: &Endpoint,
        description: &GameDescription,
    ) -> Vec<NetEvent> {
        self.sync_peer_plugins(endpoint, Some(description));
        if self.autohost {
            Vec::new()
        } else {
            vec![NetEvent::LocalNotice(Text(
                CLIENT_HOST_WELCOME_CHAT.as_bytes().to_vec(),
            ))]
        }
    }

    pub(crate) fn sync_peer_plugins(
        &self,
        endpoint: &Endpoint,
        description: Option<&GameDescription>,
    ) {
        sync_endpoint_peer_plugins_with_cache(
            self.allow_peer_uploads,
            &self.game_dir,
            self.policy.kind.game_kind(),
            &self.peer_hash_cache,
            endpoint,
            description,
        );
    }

    fn plugins_dir(&self) -> PathBuf {
        mandrake_common::fs_ci::resolve_ci_dir_or_join(&self.game_dir, "plugins")
    }

    fn has_base_tags_on_disk(&self) -> bool {
        if self.game_dir.as_os_str().is_empty() || !self.game_dir.exists() {
            return false;
        }
        match self.policy.kind {
            PolicyKind::Myth2 => !mandrake_tag::engine_tag_files(&self.game_dir, &[])
                .paths
                .is_empty(),
            PolicyKind::Tfl(_) => mandrake_tag::tag_files::open_tfl_tags(&self.game_dir).is_ok(),
            PolicyKind::Myth3(_) => !mandrake_tag::m3::m3_tag_files(&self.game_dir).is_empty(),
        }
    }

    fn validate_before_start(&self, host: &Host) -> Result<(), String> {
        if !self.has_base_tags_on_disk() {
            return Ok(());
        }
        let desc = host.lobby().description();
        validate_lobby_description(&self.game_dir, &self.policy, desc).map(|_| ())
    }

    fn enter_postgame(&mut self, now_ms: u64) {
        if self.phase == HostPhase::Postgame {
            return;
        }
        self.phase = HostPhase::Postgame;
        if self.autohost {
            self.postgame_autohost
                .reset_with_delay(now_ms, self.postgame_restart_delay);
        }
    }

    pub(crate) fn on_map_loaded(&mut self) {
        self.phase = HostPhase::InGame;
        self.postgame_autohost.cancel();
    }

    pub(crate) fn on_map_over(&mut self, core: &NetLoop) {
        self.phase = HostPhase::Ending;
        if core.ended || core.end_given_up() {
            self.enter_postgame(core.now_ms());
        }
    }

    fn execute_command(
        &mut self,
        host: &mut Host,
        from: Option<u8>,
        cmd: &HostTextCommand,
        now_ms: u64,
        out: &mut Vec<NetEvent>,
        plugins_dirty: &mut bool,
    ) {
        let plugins_dir = self.plugins_dir();
        let outcome = {
            let mut ctx = HostCommandContext {
                game_dir: &self.game_dir,
                policy: &self.policy,
                plugin_mode: PluginResolutionMode::PreserveActive {
                    plugins_dir: &plugins_dir,
                },
                permission: CommandPermission::ClientHost {
                    autohost: self.autohost,
                },
                bot_difficulty: &mut self.bot_difficulty,
                bot_fill_max: &mut self.bot_fill_max,
                autohost: self.autohost.then_some(&mut self.lobby_autohost),
                rotation: None,
                now_ms,
            };
            handle_host_command(host, &mut ctx, from, cmd)
        };
        for line in outcome.local_replies {
            out.push(NetEvent::LocalNotice(Text(
                mandrake_rec::mac_roman::encode(&line),
            )));
        }
        if outcome.plugins_dirty {
            *plugins_dirty = true;
        }
    }

    fn restart_game_on_core(&mut self, core: &mut NetLoop, plugins_dirty: &mut bool) {
        self.postgame_autohost.cancel();
        self.phase = HostPhase::Lobby;
        let now_ms = core.now_ms();
        self.lobby_autohost.reset(now_ms);
        if let Some(host) = core.endpoint.as_host_mut() {
            info!("host: Restart Game");
            host.restart_game();
            let desc = host.lobby().description().clone();
            reconcile_bots_for_description(
                host,
                &self.game_dir,
                &desc,
                &self.policy,
                &mut self.bot_fill_max,
                now_ms,
                false,
                false,
            );
            *plugins_dirty = true;
        }
    }

    fn pump_local_events(core: &mut NetLoop, out: &mut Vec<NetEvent>) {
        for _ in 0..2 {
            let (_, extra) = core.poll_events(None, |_| {});
            core.end_poll(None);
            out.extend(extra.iter().filter_map(NetEvent::from_endpoint));
        }
    }

    pub(crate) fn poll_menu(&mut self, core: &mut NetLoop, host_log_prefix: &str) -> Vec<NetEvent> {
        if core.endpoint.as_host().is_none() {
            return Vec::new();
        }
        if matches!(self.phase, HostPhase::Starting | HostPhase::InGame) && core.is_over() {
            self.on_map_over(core);
        }
        if self.phase == HostPhase::Ending && (core.ended || core.end_given_up()) {
            self.enter_postgame(core.now_ms());
        }
        let now_ms = core.now_ms();
        let host_events = core
            .endpoint
            .as_host_mut()
            .map(Host::take_events)
            .unwrap_or_default();
        let mut out = Vec::new();
        let mut plugins_dirty = false;
        let mut dirty = false;

        for e in host_events {
            match e {
                HostEvent::Joined { id, .. } => {
                    if self.phase == HostPhase::Lobby
                        && id != 0
                        && let Some(host) = core.endpoint.as_host_mut()
                        && !host.is_bot(id)
                    {
                        if self.autohost && bots_supported_for_kind(self.policy.kind.game_kind()) {
                            host.chat_as_to(
                                SERVER_NAME,
                                ChatTo::Player(u16::from(id)),
                                BOT_WELCOME_CHAT.as_bytes(),
                            );
                            dirty = true;
                        }
                        if !host.bot_ids().is_empty() || self.bot_fill_max {
                            let desc = host.lobby().description().clone();
                            reconcile_bots_for_description(
                                host,
                                &self.game_dir,
                                &desc,
                                &self.policy,
                                &mut self.bot_fill_max,
                                now_ms,
                                true,
                                false,
                            );
                            dirty = true;
                        }
                    }
                    log_host_event(host_log_prefix, &e, None);
                }
                HostEvent::PlayerChanged { id } => {
                    if self.phase == HostPhase::Lobby
                        && id != 0
                        && let Some(host) = core.endpoint.as_host_mut()
                        && !host.is_bot(id)
                        && (!host.bot_ids().is_empty() || self.bot_fill_max)
                    {
                        let desc = host.lobby().description().clone();
                        reconcile_bots_for_description(
                            host,
                            &self.game_dir,
                            &desc,
                            &self.policy,
                            &mut self.bot_fill_max,
                            now_ms,
                            true,
                            false,
                        );
                        dirty = true;
                    }
                    log_host_event(host_log_prefix, &e, None);
                }
                HostEvent::PlayerLeft { id, joined, .. } => {
                    log_host_event(host_log_prefix, &e, None);
                    if joined
                        && self.phase == HostPhase::Lobby
                        && id != 0
                        && let Some(host) = core.endpoint.as_host_mut()
                        && (!host.bot_ids().is_empty() || self.bot_fill_max)
                    {
                        let desc = host.lobby().description().clone();
                        reconcile_bots_for_description(
                            host,
                            &self.game_dir,
                            &desc,
                            &self.policy,
                            &mut self.bot_fill_max,
                            now_ms,
                            false,
                            false,
                        );
                        dirty = true;
                    }
                }
                HostEvent::Chat { from, ref chat } => {
                    if self.phase == HostPhase::Lobby
                        && let Some(cmd) = HostTextCommand::from_chat(chat)
                    {
                        if let Some(host) = core.endpoint.as_host_mut() {
                            self.execute_command(
                                host,
                                Some(from),
                                &cmd,
                                now_ms,
                                &mut out,
                                &mut plugins_dirty,
                            );
                            dirty = true;
                        }
                    } else if matches!(self.phase, HostPhase::Ending | HostPhase::Postgame)
                        && parse_bot_chat_command(chat).is_some()
                    {
                        if let Some(host) = core.endpoint.as_host_mut() {
                            host.chat_as_to(
                                SERVER_NAME,
                                ChatTo::Player(u16::from(from)),
                                b"Bots can only be changed in the lobby.",
                            );
                            dirty = true;
                        }
                    } else {
                        log_host_event(host_log_prefix, &e, None);
                    }
                }
                HostEvent::Ours { .. } => {
                    log_host_event(host_log_prefix, &e, None);
                }
                other => log_host_event(host_log_prefix, &other, None),
            }
        }

        if let Some(host) = core.endpoint.as_host_mut()
            && host.bot_ids().is_empty()
            && host.bot_evict_cap().is_some()
        {
            host.set_bot_evict_cap(None);
        }

        if self.autohost && self.phase == HostPhase::Lobby {
            let actions = core
                .endpoint
                .as_host()
                .map(|host| self.lobby_autohost.poll_host(now_ms, host))
                .unwrap_or_default();
            for action in actions {
                match action {
                    AutohostAction::Say(line) => {
                        info!("host: Autohost: {line}");
                        if let Some(host) = core.endpoint.as_host_mut() {
                            host.chat_as(autohost::NAME, line.as_bytes());
                            dirty = true;
                        }
                    }
                    AutohostAction::Start { unready } => {
                        if let Some(host) = core.endpoint.as_host_mut() {
                            for id in unready {
                                if let Ok(uid) = u8::try_from(id) {
                                    info!("host: Autohost: booting unready player {uid}");
                                    host.kick(uid);
                                }
                            }
                            match self.validate_before_start(host) {
                                Ok(()) => {
                                    info!("host: Autohost: Start");
                                    host.set_after_game(self.after_game);
                                    host.set_vets(self.carried_vets.take());
                                    host.start(crate::net_game::machine_ticks());
                                    self.phase = HostPhase::Starting;
                                    self.after_game = true;
                                    dirty = true;
                                }
                                Err(why) => {
                                    warn!("host: Autohost start refused: {why}");
                                    host.chat_as(
                                        autohost::NAME,
                                        b"Cannot start: the map doesn't load on the host.",
                                    );
                                    out.push(NetEvent::LocalNotice(Text(
                                        mandrake_rec::mac_roman::encode(&format!(
                                            "Cannot start: {why}"
                                        )),
                                    )));
                                    self.lobby_autohost.reset(now_ms);
                                    dirty = true;
                                }
                            }
                        }
                    }
                }
            }
        } else if self.autohost && self.phase == HostPhase::Postgame {
            for action in self.postgame_autohost.poll(now_ms) {
                match action {
                    PostgameAction::Announce(line) => {
                        info!("host: Autohost: {}", String::from_utf8_lossy(line));
                        if let Some(host) = core.endpoint.as_host_mut() {
                            host.chat_as(autohost::NAME, line);
                            dirty = true;
                        }
                    }
                    PostgameAction::Restart => {
                        self.restart_game_on_core(core, &mut plugins_dirty);
                        dirty = true;
                    }
                }
            }
        }

        if plugins_dirty {
            self.sync_peer_plugins(&core.endpoint, None);
        }
        if dirty {
            Self::pump_local_events(core, &mut out);
        } else {
            core.endpoint.flush();
        }
        out
    }

    pub(crate) fn handle_host_request(
        &mut self,
        core: &mut NetLoop,
        request: &NetRequest,
        send_vets: bool,
        log_prefix: &str,
    ) -> Option<Vec<NetEvent>> {
        core.endpoint.as_host()?;
        let now_ms = core.now_ms();
        let mut out = Vec::new();
        let mut plugins_dirty = false;
        let mut dirty = false;

        match request {
            NetRequest::HostCommand(text) => {
                if self.phase != HostPhase::Lobby {
                    if HostTextCommand::parse_bytes(&text.0)
                        .is_some_and(|c| matches!(c, HostTextCommand::Bot(_)))
                    {
                        out.push(NetEvent::LocalNotice(Text(
                            b"Bots can only be changed in the lobby.".to_vec(),
                        )));
                    }
                    return Some(out);
                }
                if let Some(cmd) = HostTextCommand::parse_bytes(&text.0)
                    && let Some(host) = core.endpoint.as_host_mut()
                {
                    self.execute_command(host, None, &cmd, now_ms, &mut out, &mut plugins_dirty);
                    dirty = true;
                }
            }
            NetRequest::Description(d) => {
                let desc = (**d).clone();
                self.policy.max_players = desc.parameters.max_players;
                if let Some(host) = core.endpoint.as_host_mut() {
                    host.set_description(desc.clone());
                    reconcile_bots_for_description(
                        host,
                        &self.game_dir,
                        &desc,
                        &self.policy,
                        &mut self.bot_fill_max,
                        now_ms,
                        true,
                        false,
                    );
                }
                self.sync_peer_plugins(&core.endpoint, Some(&desc));
                dirty = true;
            }
            NetRequest::Options(d) => {
                let desc = (**d).clone();
                self.policy.max_players = desc.parameters.max_players;
                if let Some(host) = core.endpoint.as_host_mut() {
                    info!("{log_prefix}: host updated game options; clearing ready states");
                    host.set_options(desc.clone());
                    if self.autohost
                        && let Some(AutohostAction::Say(line)) = self.lobby_autohost.abort()
                    {
                        host.chat_as(autohost::NAME, line.as_bytes());
                    }
                    reconcile_bots_for_description(
                        host,
                        &self.game_dir,
                        &desc,
                        &self.policy,
                        &mut self.bot_fill_max,
                        now_ms,
                        true,
                        false,
                    );
                }
                self.sync_peer_plugins(&core.endpoint, Some(&desc));
                dirty = true;
            }
            NetRequest::Password(pw) => {
                self.policy.password = pw.0.clone();
                if let Some(host) = core.endpoint.as_host_mut() {
                    host.set_password(pw.0.clone());
                }
                core.endpoint.flush();
                return Some(out);
            }
            NetRequest::Lock(locked) => {
                if let Some(host) = core.endpoint.as_host_mut() {
                    host.set_accepting(!*locked);
                }
                core.endpoint.flush();
                return Some(out);
            }
            NetRequest::Kick(id) => {
                if let (Some(host), Ok(uid)) = (core.endpoint.as_host_mut(), u8::try_from(*id)) {
                    info!("{log_prefix}: host: boot player/bot {uid}");
                    boot_player_or_bot(host, uid, &mut self.bot_fill_max);
                    dirty = true;
                }
            }
            NetRequest::Start { vets } => {
                let check = core
                    .endpoint
                    .as_host()
                    .map(|host| self.validate_before_start(host))
                    .unwrap_or(Ok(()));
                if let Err(why) = check {
                    warn!("{log_prefix}: host Start refused: {why}");
                    out.push(NetEvent::LocalNotice(Text(
                        mandrake_rec::mac_roman::encode(&format!("Cannot start: {why}")),
                    )));
                    return Some(out);
                }
                let _ = self.lobby_autohost.abort();
                self.postgame_autohost.cancel();
                self.phase = HostPhase::Starting;
                self.after_game = true;
                self.carried_vets = None;
                if let Some(host) = core.endpoint.as_host_mut() {
                    info!(
                        "{log_prefix}: host: Start (after a game: {}, vets {} bytes)",
                        vets.is_some(),
                        vets.as_ref().map_or(0, Vec::len)
                    );
                    host.set_after_game(vets.is_some());
                    host.set_vets(if send_vets { vets.clone() } else { None });
                    host.start(crate::net_game::machine_ticks());
                    dirty = true;
                }
            }
            NetRequest::Restart => {
                self.restart_game_on_core(core, &mut plugins_dirty);
                dirty = true;
            }
            NetRequest::Loaded => {
                self.on_map_loaded();
                return None;
            }
            _ => return None,
        }

        if plugins_dirty {
            self.sync_peer_plugins(&core.endpoint, None);
        }
        if dirty {
            Self::pump_local_events(core, &mut out);
        } else {
            core.endpoint.flush();
        }
        Some(out)
    }
}

pub(crate) fn sync_endpoint_peer_plugins_with_cache(
    allow_peer_uploads: bool,
    game_dir: &Path,
    kind: GameKind,
    peer_hash_cache: &HostPluginHashCache,
    endpoint: &Endpoint,
    description: Option<&GameDescription>,
) {
    let max_bytes = crate::settings::download_settings().max_bytes.clamp(
        1024 * 1024,
        mandrake_common::plugin_registry::DEFAULT_PLUGIN_MAX_DOWNLOAD_BYTES,
    );
    sync_host_endpoint_peer_plugins(
        game_dir,
        kind,
        allow_peer_uploads,
        max_bytes,
        None,
        peer_hash_cache,
        endpoint,
        description,
    );
}
