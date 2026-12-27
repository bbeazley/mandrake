use mandrake_common::game_options::TEAMS;
use mandrake_net::endpoint::{Endpoint, Host};
use mandrake_net::lobby::{ChatTo, chat as lobby_chat};
use mandrake_net::ours::is_bot_record;
use tracing::{info, warn};

use super::{BOT_READY_UP_AUTOHOST_CHAT, BOT_READY_UP_OWNER_CHAT, BOT_USAGE_CHAT, LOBBY_HELP_CHAT};
use crate::autohost::{self, Action, Autohost};
use crate::owner::Owner;
use crate::server::Server;

pub(crate) const BOT_NAMES: [&[u8]; 15] = [
    b"[Bot] Mauriac",
    b"[Bot] Rabican",
    b"[Bot] Turgeis",
    b"[Bot] Cruniac",
    b"[Bot] Skrael",
    b"[Bot] Murdoch",
    b"[Bot] Mayer",
    b"[Bot] Durak",
    b"[Bot] Alric",
    b"[Bot] Shiver",
    b"[Bot] Connacht",
    b"[Bot] Damas",
    b"[Bot] Myrdred",
    b"[Bot] Balor",
    b"[Bot] Mazzarin",
];

pub(crate) const BOT_COLORS: [[u16; 8]; 15] = [
    [0xd800, 0x2400, 0x2400, 0, 0xf000, 0xc800, 0x3000, 0],
    [0x2000, 0x5800, 0xd800, 0, 0xd800, 0xd800, 0xe800, 0],
    [0x2400, 0xa800, 0x3400, 0, 0xe000, 0xd000, 0x6000, 0],
    [0xe800, 0xb800, 0x1800, 0, 0x3800, 0x2800, 0x1800, 0],
    [0x8800, 0x2800, 0xc800, 0, 0xe000, 0xc000, 0xf800, 0],
    [0x1800, 0xb800, 0xb800, 0, 0x1000, 0x3800, 0x4800, 0],
    [0xe800, 0x6800, 0x1800, 0, 0x4000, 0x2000, 0x1000, 0],
    [0x9800, 0x9800, 0xa800, 0, 0x3000, 0x3000, 0x4000, 0],
    [0x6800, 0xb800, 0x2000, 0, 0x2800, 0x4800, 0x1000, 0],
    [0xc800, 0x3000, 0x8800, 0, 0xf800, 0xc800, 0xe000, 0],
    [0x4800, 0x8800, 0xe800, 0, 0x1800, 0x2800, 0x5800, 0],
    [0xa800, 0x6800, 0x3000, 0, 0xe800, 0xd000, 0xa000, 0],
    [0x3800, 0x3800, 0x4800, 0, 0xc800, 0x2800, 0x2800, 0],
    [0xb800, 0x1800, 0x1800, 0, 0x2000, 0x2000, 0x2000, 0],
    [0xd800, 0xd800, 0xc000, 0, 0x2800, 0x5800, 0x9800, 0],
];

pub(super) fn format_bot_status_chat(
    count: usize,
    max_bots: usize,
    diff: crate::bot::BotDifficulty,
    teamed: bool,
) -> String {
    let mode = if teamed { "team" } else { "ffa" };
    format!(
        "Bots in lobby: {count} / {max_bots} ({}, {mode}). Use .bot <num> (easy/normal/hard) (team/ffa).",
        diff.as_str()
    )
}

impl Server {
    pub(super) fn handle_lobby_help_chat(&self, host: &mut mandrake_net::endpoint::Host, from: u8) {
        let is_human = host
            .topology()
            .player(from)
            .is_some_and(|p| p.id != 0 && !is_bot_record(&p.data));
        if !is_human {
            return;
        }
        host.chat_as_to(
            crate::owner::SERVER_NAME,
            ChatTo::Player(u16::from(from)),
            LOBBY_HELP_CHAT.as_bytes(),
        );
    }

    pub(super) fn handle_lobby_mode_chat(
        &mut self,
        host: &mut mandrake_net::endpoint::Host,
        owner: &Owner,
        autohost: &mut Autohost,
        from: u8,
        arg: &str,
    ) -> bool {
        let is_human = host
            .topology()
            .player(from)
            .is_some_and(|p| p.id != 0 && !is_bot_record(&p.data));
        if !is_human {
            return false;
        }
        let whisper = ChatTo::Player(u16::from(from));
        let trimmed = arg.trim();
        if trimmed.is_empty() || is_bot_help_token(trimmed) {
            let current =
                crate::bot::trace::game_type_name(host.lobby().description().parameters.game_type);
            let line = format!(
                "Current mode: {current}. Modes: bc, stb, lmoth, scav, rally, ctf, bop, ter, cap, koth, stampede, ass, hunt."
            );
            host.chat_as_to(crate::owner::SERVER_NAME, whisper, line.as_bytes());
            return false;
        }
        if owner.id().is_some() && !owner.is(from) {
            host.chat_as_to(
                crate::owner::SERVER_NAME,
                whisper,
                b"Only the game owner can change the game mode.",
            );
            return false;
        }
        let Some(mode_id) = parse_game_mode(trimmed) else {
            host.chat_as_to(
                crate::owner::SERVER_NAME,
                whisper,
                b"Unknown mode. Modes: bc, stb, lmoth, scav, rally, ctf, bop, ter, cap, koth, stampede, ass, hunt (or 0-12).",
            );
            return false;
        };
        let mut d = host.lobby().description().clone();
        d.parameters.game_type = mode_id;
        match self.check_lobby_description(&d) {
            Ok(map_name) => {
                if !map_name.is_empty() {
                    d.map_name = map_name;
                }
                self.description = d;
                self.set_password_flag();
                host.set_options(self.description.clone());
                let policy = self.policy();
                crate::owner::reconcile_bots_for_description_with_fill(
                    host,
                    &self.game_dir,
                    &self.description,
                    &policy,
                    &mut self.bot_fill_max,
                    0,
                    true,
                );
                if let Some(Action::Say(text)) = autohost.abort() {
                    info!("lobby: Autohost: {text}");
                    host.chat_as(autohost::NAME, text.as_bytes());
                }
                let name = crate::bot::trace::game_type_name(mode_id);
                let line = format!("Game type set to {name}.");
                info!("lobby: player {from} set mode to {name} ({mode_id})");
                host.chat_as(crate::owner::SERVER_NAME, line.as_bytes());
                true
            }
            Err(err) => {
                let line = format!("Cannot set mode: {err}");
                let encoded = mandrake_rec::mac_roman::encode(&line);
                host.chat_as_to(crate::owner::SERVER_NAME, whisper, &encoded);
                false
            }
        }
    }

    pub(super) fn handle_lobby_map_chat(
        &mut self,
        host: &mut mandrake_net::endpoint::Host,
        owner: &Owner,
        autohost: &mut Autohost,
        from: u8,
        arg: &str,
    ) -> bool {
        let is_human = host
            .topology()
            .player(from)
            .is_some_and(|p| p.id != 0 && !is_bot_record(&p.data));
        if !is_human {
            return false;
        }
        let whisper = ChatTo::Player(u16::from(from));
        let trimmed = arg.trim();
        if trimmed.is_empty() || is_bot_help_token(trimmed) {
            let desc = host.lobby().description();
            let fourcc = String::from_utf8_lossy(&desc.parameters.mesh);
            let map_name = crate::stats::decode_myth2_text(&desc.map_name);
            let line = if map_name.is_empty() {
                format!("Current map: {fourcc}. Use .map <4cc> (e.g. 85gi, 10ph, 50gu, 87lb).")
            } else {
                format!(
                    "Current map: {map_name} ({fourcc}). Use .map <4cc> (e.g. 85gi, 10ph, 50gu, 87lb)."
                )
            };
            let encoded = mandrake_rec::mac_roman::encode(&line);
            host.chat_as_to(crate::owner::SERVER_NAME, whisper, &encoded);
            return false;
        }
        if owner.id().is_some() && !owner.is(from) {
            host.chat_as_to(
                crate::owner::SERVER_NAME,
                whisper,
                b"Only the game owner can change the map.",
            );
            return false;
        }
        let Some(fourcc) = parse_map_fourcc(trimmed) else {
            host.chat_as_to(
                crate::owner::SERVER_NAME,
                whisper,
                b"Usage: .map <4cc> (4-character map tag, e.g. 85gi, 10ph, 50gu, 87lb).",
            );
            return false;
        };
        let mut d = host.lobby().description().clone();
        d.parameters.mesh = fourcc;
        d.map_name = Vec::new();
        let resolved = self
            .resolve_plugins_for_target_map(None, &mut d)
            .and_then(|()| self.check_lobby_description(&d));
        match resolved {
            Ok(map_name) => {
                d.map_name = map_name;
                let display_name = crate::stats::decode_myth2_text(&d.map_name);
                let tag_str = String::from_utf8_lossy(&fourcc).into_owned();
                self.description = d;
                self.set_password_flag();
                host.set_options(self.description.clone());
                let policy = self.policy();
                crate::owner::reconcile_bots_for_description_with_fill(
                    host,
                    &self.game_dir,
                    &self.description,
                    &policy,
                    &mut self.bot_fill_max,
                    0,
                    true,
                );
                if let Some(Action::Say(text)) = autohost.abort() {
                    info!("lobby: Autohost: {text}");
                    host.chat_as(autohost::NAME, text.as_bytes());
                }
                let line = if display_name.is_empty() {
                    format!("Map set to {tag_str}.")
                } else {
                    format!("Map set to {display_name} ({tag_str}).")
                };
                info!("lobby: player {from} set map to {display_name} ({tag_str})");
                let encoded = mandrake_rec::mac_roman::encode(&line);
                host.chat_as(crate::owner::SERVER_NAME, &encoded);
                true
            }
            Err(err) => {
                let line = format!("Cannot set map: {err}");
                let encoded = mandrake_rec::mac_roman::encode(&line);
                host.chat_as_to(crate::owner::SERVER_NAME, whisper, &encoded);
                false
            }
        }
    }

    pub(crate) fn advance_rotation(&mut self, host: &mut Host) -> Result<String, String> {
        let len = self.config.game.rotation.len();
        if len == 0 {
            return Err("No map rotation is configured.".to_owned());
        }
        let next_idx = (self.rotation_index + 1) % len;
        self.apply_rotation_index(host, next_idx)
    }

    fn apply_rotation_index(&mut self, host: &mut Host, next_idx: usize) -> Result<String, String> {
        let entry = self.config.game.rotation[next_idx].clone();
        let game_type = entry
            .game_type
            .or(self.config.game.game_type)
            .unwrap_or(crate::config::DEFAULT_MYTH2_GAME_TYPE);
        let time_limit_minutes = entry
            .time_limit_minutes
            .or(self.config.game.time_limit_minutes)
            .unwrap_or(crate::config::DEFAULT_MYTH2_TIME_LIMIT_MINUTES);
        let mut d = host.lobby().description().clone();
        d.parameters.mesh = entry.map;
        d.parameters.game_type = game_type;
        d.parameters.time_limit = time_limit_minutes.saturating_mul(1800);
        d.map_name = Vec::new();
        if self.config.game.description_file.is_none()
            || entry.plugins.is_some()
            || !self.config.game.plugins.is_empty()
        {
            self.resolve_plugins_for_target_map(entry.plugins.as_deref(), &mut d)?;
        }
        let map_name = self.check_lobby_description(&d)?;
        self.rotation_index = next_idx;
        d.map_name = map_name;
        let display_name = crate::stats::decode_myth2_text(&d.map_name);
        let tag_str = String::from_utf8_lossy(&entry.map).into_owned();
        let mode_name = crate::bot::trace::game_type_name(game_type);
        self.description = d;
        self.set_password_flag();
        host.set_options(self.description.clone());
        let policy = self.policy();
        crate::owner::reconcile_bots_for_description_with_fill(
            host,
            &self.game_dir,
            &self.description,
            &policy,
            &mut self.bot_fill_max,
            0,
            true,
        );
        let summary = if display_name.is_empty() {
            format!("Next map: {tag_str}, {mode_name}.")
        } else {
            format!("Next map: {display_name} ({tag_str}), {mode_name}.")
        };
        Ok(summary)
    }

    pub(crate) fn auto_advance_rotation(&mut self, endpoint: &mut Endpoint) {
        let len = self.config.game.rotation.len();
        if len == 0 {
            return;
        }
        let start_idx = self.rotation_index;
        let host = endpoint.as_host_mut().expect("a host");
        for step in 1..=len {
            let candidate_idx = (start_idx + step) % len;
            match self.apply_rotation_index(host, candidate_idx) {
                Ok(summary) => {
                    info!("lobby: rotation: {summary}");
                    let encoded = mandrake_rec::mac_roman::encode(&summary);
                    host.chat_as(crate::owner::SERVER_NAME, &encoded);
                    return;
                }
                Err(err) => {
                    warn!("lobby: rotation entry {candidate_idx} failed validation: {err}");
                }
            }
        }
    }

    pub(super) fn handle_lobby_next_chat(
        &mut self,
        host: &mut mandrake_net::endpoint::Host,
        owner: &Owner,
        autohost: &mut Autohost,
        from: u8,
    ) -> bool {
        let is_human = host
            .topology()
            .player(from)
            .is_some_and(|p| p.id != 0 && !is_bot_record(&p.data));
        if !is_human {
            return false;
        }
        let whisper = ChatTo::Player(u16::from(from));
        if owner.id().is_some() && !owner.is(from) {
            host.chat_as_to(
                crate::owner::SERVER_NAME,
                whisper,
                b"Only the game owner can advance the map rotation.",
            );
            return false;
        }
        if self.config.game.rotation.is_empty() {
            host.chat_as_to(
                crate::owner::SERVER_NAME,
                whisper,
                b"No map rotation is configured.",
            );
            return false;
        }
        match self.advance_rotation(host) {
            Ok(summary) => {
                if let Some(Action::Say(text)) = autohost.abort() {
                    info!("lobby: Autohost: {text}");
                    host.chat_as(autohost::NAME, text.as_bytes());
                }
                info!("lobby: player {from} advanced rotation: {summary}");
                let encoded = mandrake_rec::mac_roman::encode(&summary);
                host.chat_as(crate::owner::SERVER_NAME, &encoded);
                true
            }
            Err(err) => {
                let line = format!("Cannot advance rotation: {err}");
                let encoded = mandrake_rec::mac_roman::encode(&line);
                host.chat_as_to(crate::owner::SERVER_NAME, whisper, &encoded);
                false
            }
        }
    }

    pub(super) fn handle_lobby_bot_chat(
        &mut self,
        host: &mut Host,
        owner: &Owner,
        from: Option<u8>,
        arg: &str,
        now_ms: u64,
    ) -> bool {
        self.handle_lobby_bot_command(host, owner, from, arg, now_ms)
            .unwrap_or(false)
    }

    pub(super) fn handle_lobby_bot_command(
        &mut self,
        host: &mut Host,
        owner: &Owner,
        from: Option<u8>,
        arg: &str,
        now_ms: u64,
    ) -> Result<bool, String> {
        let is_human = |from| {
            host.topology()
                .player(from)
                .is_some_and(|p| p.id != 0 && !is_bot_record(&p.data))
        };
        if let Some(f) = from
            && !is_human(f)
        {
            return Err(format!("no human player {f}"));
        }
        info!("lobby: bot command from player {from:?}: {arg:?}");
        let whisper = from.map_or(ChatTo::All, |f| ChatTo::Player(u16::from(f)));
        if !crate::owner::bots_supported_for_kind(self.config.kind) {
            host.chat_as_to(
                crate::owner::SERVER_NAME,
                whisper,
                crate::owner::BOTS_MYTH2_ONLY_LINE,
            );
            return Err(String::from_utf8_lossy(crate::owner::BOTS_MYTH2_ONLY_LINE).into_owned());
        }
        let desc = host.lobby().description().clone();
        let before = host.bot_ids().len();
        let supported = crate::owner::bots_mode_supported(&desc);
        let policy = self.policy();
        let humans = crate::owner::human_count_on_host(host);
        let current_max_bots = crate::owner::max_bots_for_lobby(
            host,
            &self.game_dir,
            &desc,
            &policy,
            host.bot_team_mode(),
        );
        let tokens: Vec<&str> = arg.split_whitespace().collect();
        if tokens.is_empty() || (tokens.len() == 1 && is_bot_help_token(tokens[0])) {
            let line = format_bot_status_chat(
                before,
                current_max_bots,
                self.bot_difficulty,
                host.bot_team_mode(),
            );
            host.chat_as_to(crate::owner::SERVER_NAME, whisper, line.as_bytes());
            return Ok(false);
        }
        if owner.id().is_some() && !from.is_some_and(|f| owner.is(f)) {
            host.chat_as_to(
                crate::owner::SERVER_NAME,
                whisper,
                crate::owner::BOTS_OWNER_ONLY_LINE,
            );
            return Err(String::from_utf8_lossy(crate::owner::BOTS_OWNER_ONLY_LINE).into_owned());
        }

        let mut count_arg: Option<BotCountArg> = None;
        let mut requested_diff: Option<crate::bot::BotDifficulty> = None;
        let mut requested_team: Option<BotTeamArg> = None;
        for &tok in &tokens {
            if let Some(c) = BotCountArg::parse(tok) {
                if count_arg.replace(c).is_some() {
                    host.chat_as_to(
                        crate::owner::SERVER_NAME,
                        whisper,
                        BOT_USAGE_CHAT.as_bytes(),
                    );
                    return Err(BOT_USAGE_CHAT.to_owned());
                }
            } else if let Some(d) = crate::bot::BotDifficulty::parse(tok) {
                if requested_diff.replace(d).is_some() {
                    host.chat_as_to(
                        crate::owner::SERVER_NAME,
                        whisper,
                        BOT_USAGE_CHAT.as_bytes(),
                    );
                    return Err(BOT_USAGE_CHAT.to_owned());
                }
            } else if let Some(t) = BotTeamArg::parse(tok) {
                if requested_team.replace(t).is_some() {
                    host.chat_as_to(
                        crate::owner::SERVER_NAME,
                        whisper,
                        BOT_USAGE_CHAT.as_bytes(),
                    );
                    return Err(BOT_USAGE_CHAT.to_owned());
                }
            } else {
                host.chat_as_to(
                    crate::owner::SERVER_NAME,
                    whisper,
                    BOT_USAGE_CHAT.as_bytes(),
                );
                return Err(BOT_USAGE_CHAT.to_owned());
            }
        }

        let wants_clear_only =
            matches!(count_arg, Some(BotCountArg::Clear | BotCountArg::Exact(0)))
                && requested_diff.is_none()
                && requested_team.is_none();
        if !supported && !wants_clear_only {
            host.chat_as_to(
                crate::owner::SERVER_NAME,
                whisper,
                crate::owner::BOTS_UNSUPPORTED_MODE_LINE,
            );
            return Err(
                String::from_utf8_lossy(crate::owner::BOTS_UNSUPPORTED_MODE_LINE).into_owned(),
            );
        }

        let teams_enabled = desc.parameters.options & TEAMS != 0;
        if requested_team == Some(BotTeamArg::Team) && !teams_enabled {
            host.chat_as_to(
                crate::owner::SERVER_NAME,
                whisper,
                crate::owner::BOTS_TEAMS_DISABLED_LINE,
            );
            return Err(
                String::from_utf8_lossy(crate::owner::BOTS_TEAMS_DISABLED_LINE).into_owned(),
            );
        }

        let prev_team_mode = host.bot_team_mode();
        let new_team_mode = match requested_team {
            Some(BotTeamArg::Team) => true,
            Some(BotTeamArg::Ffa) => false,
            None => prev_team_mode,
        };
        let max_bots =
            crate::owner::max_bots_for_lobby(host, &self.game_dir, &desc, &policy, new_team_mode);

        let requested = match count_arg {
            Some(BotCountArg::Exact(n)) => n,
            Some(BotCountArg::Max) => max_bots,
            Some(BotCountArg::Clear) => 0,
            Some(BotCountArg::Add(delta)) => before.saturating_add(delta),
            Some(BotCountArg::Sub(delta)) => before.saturating_sub(delta),
            None => {
                if self.bot_fill_max {
                    max_bots
                } else if before == 0 && requested_diff.is_some() && max_bots >= 1 {
                    1
                } else {
                    before
                }
            }
        };

        let prev_diff = self.bot_difficulty;
        if let Some(d) = requested_diff {
            self.bot_difficulty = d;
        }
        let diff_changed = self.bot_difficulty != prev_diff;
        host.set_bot_team_mode(new_team_mode);
        let team_changed = host.bot_team_mode() != prev_team_mode;

        let target = requested.min(max_bots);
        if target > 0 {
            host.set_bot_evict_cap(Some(1 + humans + max_bots));
        }
        while host.bot_ids().len() < target {
            let (name, colors) = next_bot_appearance(host);
            if host.add_bot(name, colors, now_ms).is_none() {
                break;
            }
        }
        while host.bot_ids().len() > target {
            let Some(&id) = host.bot_ids().last() else {
                break;
            };
            host.remove_bot(id);
        }
        let actual = host.bot_ids().len();
        if actual == 0 {
            host.set_bot_evict_cap(None);
        } else {
            host.set_bot_evict_cap(Some(1 + humans + max_bots));
        }
        match count_arg {
            Some(BotCountArg::Max) => {
                self.bot_fill_max = actual > 0;
            }
            Some(
                BotCountArg::Exact(_)
                | BotCountArg::Clear
                | BotCountArg::Add(_)
                | BotCountArg::Sub(_),
            ) => {
                self.bot_fill_max = false;
            }
            None => {}
        }

        let teamed = host.bot_team_mode();
        let mode_str = if teamed { "team" } else { "ffa" };
        if requested > max_bots {
            let line = if teamed || team_changed {
                format!(
                    "Bots set to {actual} ({}, {mode_str}, clamped to max {max_bots}).",
                    self.bot_difficulty.as_str()
                )
            } else if requested_diff.is_some() {
                format!(
                    "Bots set to {actual} ({}, clamped to max {max_bots}).",
                    self.bot_difficulty.as_str()
                )
            } else {
                format!("Bots set to {actual} (clamped to max {max_bots}).")
            };
            if actual != before || diff_changed || team_changed {
                host.chat_as(crate::owner::SERVER_NAME, line.as_bytes());
            } else {
                host.chat_as_to(crate::owner::SERVER_NAME, whisper, line.as_bytes());
            }
        } else if actual != before {
            let line = if actual == 0 {
                String::from("Bots set to 0.")
            } else if teamed || team_changed {
                format!(
                    "Bots set to {actual} ({}, {mode_str}).",
                    self.bot_difficulty.as_str()
                )
            } else {
                format!("Bots set to {actual} ({}).", self.bot_difficulty.as_str())
            };
            host.chat_as(crate::owner::SERVER_NAME, line.as_bytes());
        } else if team_changed && diff_changed {
            let line = format!(
                "Bots set to {}, {mode_str} ({actual} / {max_bots} bots).",
                self.bot_difficulty.as_str()
            );
            host.chat_as(crate::owner::SERVER_NAME, line.as_bytes());
        } else if team_changed {
            let line = format!("Bot teams set to {mode_str} ({actual} / {max_bots} bots).");
            host.chat_as(crate::owner::SERVER_NAME, line.as_bytes());
        } else if diff_changed {
            let line = format!(
                "Bot difficulty set to {} ({actual} / {max_bots} bots).",
                self.bot_difficulty.as_str()
            );
            host.chat_as(crate::owner::SERVER_NAME, line.as_bytes());
        } else {
            let line = format_bot_status_chat(actual, max_bots, self.bot_difficulty, teamed);
            host.chat_as_to(crate::owner::SERVER_NAME, whisper, line.as_bytes());
        }
        if self.control.is_none() && actual > 0 {
            match owner.id() {
                None if actual > before || diff_changed || team_changed => {
                    let has_unready_human = host.topology().joined().any(|p| {
                        p.id != 0
                            && !is_bot_record(&p.data)
                            && !autohost::counts_ready(self.config.kind, p.data.ready)
                    });
                    if has_unready_human {
                        host.chat_as(
                            crate::owner::SERVER_NAME,
                            BOT_READY_UP_AUTOHOST_CHAT.as_bytes(),
                        );
                    }
                }
                Some(owner_id) if actual > before => {
                    let has_unready_guest = host.topology().joined().any(|p| {
                        p.id != 0
                            && p.id != u16::from(owner_id)
                            && !is_bot_record(&p.data)
                            && !autohost::counts_ready(self.config.kind, p.data.ready)
                    });
                    if has_unready_guest {
                        host.chat_as(
                            crate::owner::SERVER_NAME,
                            BOT_READY_UP_OWNER_CHAT.as_bytes(),
                        );
                    }
                }
                _ => {}
            }
        }
        Ok(actual != before || team_changed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BotTeamArg {
    Team,
    Ffa,
}

impl BotTeamArg {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let cleaned = raw.trim_matches(|c: char| {
            c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | ',')
        });
        if cleaned.eq_ignore_ascii_case("team") || cleaned.eq_ignore_ascii_case("teams") {
            Some(Self::Team)
        } else if cleaned.eq_ignore_ascii_case("ffa") || cleaned.eq_ignore_ascii_case("solo") {
            Some(Self::Ffa)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BotCountArg {
    Exact(usize),
    Max,
    Clear,
    Add(usize),
    Sub(usize),
}

impl BotCountArg {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let cleaned = raw.trim_matches(|c: char| {
            c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | ',')
        });
        if cleaned.is_empty() {
            return None;
        }
        if let Some(rest) = cleaned.strip_prefix('+') {
            if rest.is_empty() {
                return Some(Self::Add(1));
            }
            if rest.bytes().all(|b| b.is_ascii_digit())
                && let Ok(delta) = rest.parse::<usize>()
            {
                return Some(Self::Add(delta));
            }
            return None;
        }
        if let Some(rest) = cleaned.strip_prefix('-') {
            if rest.is_empty() {
                return Some(Self::Sub(1));
            }
            if rest.bytes().all(|b| b.is_ascii_digit())
                && let Ok(delta) = rest.parse::<usize>()
            {
                return Some(Self::Sub(delta));
            }
            return None;
        }
        if cleaned.eq_ignore_ascii_case("max")
            || cleaned.eq_ignore_ascii_case("fill")
            || cleaned.eq_ignore_ascii_case("full")
        {
            return Some(Self::Max);
        }
        if cleaned.eq_ignore_ascii_case("clear")
            || cleaned.eq_ignore_ascii_case("off")
            || cleaned.eq_ignore_ascii_case("none")
        {
            return Some(Self::Clear);
        }
        if cleaned.bytes().all(|b| b.is_ascii_digit())
            && let Ok(n) = cleaned.parse::<usize>()
        {
            return Some(Self::Exact(n));
        }
        None
    }
}

fn is_bot_help_token(raw: &str) -> bool {
    let cleaned = raw.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | ',' | '.')
    });
    cleaned == "?" || cleaned.eq_ignore_ascii_case("help")
}

fn strip_myth2_font_codes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let a = bytes[i];
        let b = bytes.get(i + 1).copied().unwrap_or(0);
        if a == b'|' && b != 0 && b != b'\r' {
            i += 2;
            if b == b'|' {
                out.push(b'|');
            }
            continue;
        }
        out.push(a);
        i += 1;
    }
    out
}

pub(crate) fn next_bot_appearance(
    host: &mandrake_net::endpoint::Host,
) -> (&'static [u8], [u16; 8]) {
    for (idx, &candidate) in BOT_NAMES.iter().enumerate() {
        let taken = host.topology().joined().any(|p| {
            mandrake_net::player_data::until_nul(&p.data.appearance.name) == candidate
                || p.name.as_slice() == candidate
        });
        if !taken {
            return (candidate, BOT_COLORS[idx]);
        }
    }
    let idx = host.bot_ids().len() % BOT_NAMES.len();
    (BOT_NAMES[idx], BOT_COLORS[idx])
}

fn extract_server_chat_text(chat: &mandrake_net::wire::Chat) -> Option<String> {
    let mode = chat.words[5];
    let target = chat.words[6];
    let to_server = mode == lobby_chat::PLAYER && target == 0;
    let to_all = mode == lobby_chat::ALL;
    if !to_server && !to_all {
        return None;
    }
    let raw = mandrake_net::player_data::until_nul(&chat.text);
    let cleaned = strip_myth2_font_codes(raw);
    let decoded = mandrake_rec::mac_roman::decode(&cleaned);
    Some(decoded.trim().to_owned())
}

fn parse_dot_bang_command(trimmed: &str, command: &str) -> Option<String> {
    let first = trimmed.as_bytes().first().copied()?;
    if first != b'.' && first != b'!' {
        return None;
    }
    let after_prefix = &trimmed[1..];
    let cmd_len = command.len();
    let head = after_prefix.get(..cmd_len)?;
    if !head.eq_ignore_ascii_case(command) {
        return None;
    }
    let rest = &after_prefix[cmd_len..];
    if let Some(ch) = rest.chars().next()
        && !ch.is_whitespace()
    {
        return None;
    }
    Some(rest.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn normalize_bot_command_args(raw: &str) -> String {
    raw.split_whitespace()
        .map(|tok| {
            tok.trim_matches(|c: char| matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']'))
        })
        .filter(|tok| !tok.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn parse_bot_chat_command(chat: &mandrake_net::wire::Chat) -> Option<String> {
    let text = extract_server_chat_text(chat)?;
    let trimmed = text
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\''))
        .trim();
    let args = parse_dot_bang_command(trimmed, "bot")
        .or_else(|| parse_dot_bang_command(trimmed, "bots"))?;
    Some(normalize_bot_command_args(&args))
}

pub(crate) fn parse_help_chat_command(chat: &mandrake_net::wire::Chat) -> bool {
    extract_server_chat_text(chat)
        .and_then(|t| parse_dot_bang_command(&t, "help"))
        .is_some()
}

pub(crate) fn parse_mode_chat_command(chat: &mandrake_net::wire::Chat) -> Option<String> {
    let text = extract_server_chat_text(chat)?;
    parse_dot_bang_command(&text, "mode")
        .or_else(|| parse_dot_bang_command(&text, "modes").filter(|a| a.is_empty()))
}

pub(crate) fn parse_map_chat_command(chat: &mandrake_net::wire::Chat) -> Option<String> {
    let text = extract_server_chat_text(chat)?;
    parse_dot_bang_command(&text, "map")
        .or_else(|| parse_dot_bang_command(&text, "maps").filter(|a| a.is_empty()))
}

pub(crate) fn parse_next_chat_command(chat: &mandrake_net::wire::Chat) -> bool {
    extract_server_chat_text(chat)
        .and_then(|t| parse_dot_bang_command(&t, "next"))
        .is_some()
}

pub(super) fn parse_game_mode(raw: &str) -> Option<i16> {
    let token = raw.trim().to_ascii_lowercase();
    match token.as_str() {
        "0" | "bc" | "bodycount" => Some(0),
        "1" | "stb" | "bacon" => Some(1),
        "2" | "lmoth" => Some(2),
        "3" | "scav" => Some(3),
        "4" | "rally" => Some(4),
        "5" | "ctf" => Some(5),
        "6" | "bop" | "balls" => Some(6),
        "7" | "ter" | "territories" => Some(7),
        "8" | "cap" | "captures" => Some(8),
        "9" | "koth" => Some(9),
        "10" | "stampede" => Some(10),
        "11" | "ass" | "assassin" => Some(11),
        "12" | "hunt" | "hunting" => Some(12),
        _ => None,
    }
}

pub(super) fn parse_map_fourcc(raw: &str) -> Option<[u8; 4]> {
    let bytes = raw.as_bytes();
    if bytes.len() != 4
        || !raw.is_ascii()
        || bytes
            .iter()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return None;
    }
    Some([bytes[0], bytes[1], bytes[2], bytes[3]])
}
