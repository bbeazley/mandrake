use std::collections::BTreeSet;
use std::path::Path;

use mandrake_bot::{BotDifficulty, game_type_name};
use mandrake_common::game_options::TEAMS;
use mandrake_net::endpoint::Host;
use mandrake_net::game_description::{FLAG_PASSWORD, GameDescription, MAX_PLAYERS};
use mandrake_net::lobby::{ChatTo, chat as lobby_chat};
use mandrake_net::ours::is_bot_record;
use mandrake_net::player_data::until_nul;
use mandrake_net::wire::Chat;

use crate::autohost::{self, Action as AutohostAction, Autohost, counts_ready};
use crate::capacity::{
    Policy, bots_mode_supported, bots_supported_for_kind, max_bots_for_lobby, non_bot_joined_count,
    reconcile_bots_for_description,
};
use crate::plugins::{
    PluginResolutionMode, decode_display_text, list_installed_multiplayer_maps,
    resolve_plugins_for_target_map, strip_myth2_font_codes, validate_lobby_description,
};

pub const SERVER_NAME: &[u8] = b"Server";
pub const BOT_WELCOME_CHAT: &str = "AI Bots: type .bot 3 (or .bot 3 hard team, .bot 0 to clear).";
pub const CLIENT_HOST_WELCOME_CHAT: &str =
    "AI Bots: type .bot 3 (or .bot max, .help for host commands).";
pub const BOT_USAGE_CHAT: &str = "Usage: .bot <num> (easy/normal/hard) (team/ffa)";
pub const BOT_READY_UP_AUTOHOST_CHAT: &str =
    "Ready Up! Click Ready to start the 20s Autohost countdown.";
pub const BOT_READY_UP_OWNER_CHAT: &str = "Ready Up!";
pub const BOT_READY_UP_HOST_CHAT: &str = "Ready Up!";
pub const LOBBY_HELP_CHAT: &str = "Commands: .bot <num/max> (easy/normal/hard) (team/ffa), .mode <bc/koth/lmoth/stb/ter/ctf/...>, .map <4cc>, .next (or !bot, !mode, !map, !next).";

pub const BOTS_MYTH2_ONLY_LINE: &[u8] =
    b"Bots are only supported in Myth II, The Fallen Lords, and Myth III.";
pub const BOTS_OWNER_ONLY_LINE: &[u8] = b"Only the game owner can change bots.";
pub const BOTS_HOST_ONLY_LINE: &[u8] = b"Only the game host can change bots.";
pub const BOTS_UNSUPPORTED_MODE_LINE: &[u8] =
    b"Bots are only supported in non-cooperative multiplayer modes.";
pub const BOTS_REMOVED_MODE_LINE: &[u8] =
    b"Bots removed: bots are only supported in non-cooperative multiplayer modes.";
pub const BOTS_TEAMS_DISABLED_LINE: &[u8] =
    b"Bot teams require the Teams game option to be enabled.";

pub const BOT_NAMES: [&[u8]; 15] = [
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

pub const BOT_COLORS: [[u16; 8]; 15] = [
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotTeamArg {
    Team,
    Ffa,
}

impl BotTeamArg {
    pub fn parse(raw: &str) -> Option<Self> {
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
pub enum BotCountArg {
    Exact(usize),
    Max,
    Clear,
    Add(usize),
    Sub(usize),
}

impl BotCountArg {
    pub fn parse(raw: &str) -> Option<Self> {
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

pub fn format_bot_status_chat(
    count: usize,
    max_bots: usize,
    diff: BotDifficulty,
    teamed: bool,
) -> String {
    let mode = if teamed { "team" } else { "ffa" };
    format!(
        "Bots in lobby: {count} / {max_bots} ({}, {mode}). Use .bot <num> (easy/normal/hard) (team/ffa).",
        diff.as_str()
    )
}

pub fn next_bot_appearance(host: &Host) -> (&'static [u8], [u16; 8]) {
    for (idx, &candidate) in BOT_NAMES.iter().enumerate() {
        let taken = host.topology().joined().any(|p| {
            until_nul(&p.data.appearance.name) == candidate || p.name.as_slice() == candidate
        });
        if !taken {
            return (candidate, BOT_COLORS[idx]);
        }
    }
    let idx = host.bot_ids().len() % BOT_NAMES.len();
    (BOT_NAMES[idx], BOT_COLORS[idx])
}

pub fn boot_player_or_bot(host: &mut Host, id: u8, bot_fill_max: &mut bool) -> bool {
    if id == 0 || host.topology().player(id).is_none() {
        return false;
    }
    if host.is_bot(id) {
        *bot_fill_max = false;
        let removed = host.remove_bot(id);
        if host.bot_ids().is_empty() {
            host.set_bot_evict_cap(None);
        }
        removed
    } else {
        host.boot(id);
        true
    }
}

fn is_help_token(raw: &str) -> bool {
    let cleaned = raw.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | ',' | '.')
    });
    cleaned == "?" || cleaned.eq_ignore_ascii_case("help")
}

fn extract_server_chat_text(chat: &Chat) -> Option<String> {
    let mode = chat.words[5];
    let target = chat.words[6];
    let to_server = mode == lobby_chat::PLAYER && target == 0;
    let to_all = mode == lobby_chat::ALL;
    if !to_server && !to_all {
        return None;
    }
    let raw = until_nul(&chat.text);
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

pub fn parse_bot_chat_command(chat: &Chat) -> Option<String> {
    let text = extract_server_chat_text(chat)?;
    parse_bot_text(&text)
}

fn parse_bot_text(text: &str) -> Option<String> {
    let trimmed = text
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\''))
        .trim();
    let args = parse_dot_bang_command(trimmed, "bot")
        .or_else(|| parse_dot_bang_command(trimmed, "bots"))?;
    Some(normalize_bot_command_args(&args))
}

pub fn parse_help_chat_command(chat: &Chat) -> bool {
    extract_server_chat_text(chat)
        .and_then(|t| parse_dot_bang_command(&t, "help"))
        .is_some()
}

pub fn parse_mode_chat_command(chat: &Chat) -> Option<String> {
    let text = extract_server_chat_text(chat)?;
    parse_dot_bang_command(&text, "mode")
        .or_else(|| parse_dot_bang_command(&text, "modes").filter(|a| a.is_empty()))
}

pub fn parse_map_chat_command(chat: &Chat) -> Option<String> {
    let text = extract_server_chat_text(chat)?;
    parse_dot_bang_command(&text, "map")
        .or_else(|| parse_dot_bang_command(&text, "maps").filter(|a| a.is_empty()))
}

pub fn parse_maps_chat_command(chat: &Chat) -> Option<String> {
    let text = extract_server_chat_text(chat)?;
    parse_dot_bang_command(&text, "maps")
}

pub fn parse_next_chat_command(chat: &Chat) -> bool {
    extract_server_chat_text(chat)
        .and_then(|t| parse_dot_bang_command(&t, "next"))
        .is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostTextCommand {
    Bot(String),
    Mode(String),
    Modes,
    Map(String),
    Maps(String),
    Next,
    Help,
}

impl HostTextCommand {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if let Some(arg) = parse_bot_text(trimmed) {
            return Some(Self::Bot(arg));
        }
        if parse_dot_bang_command(trimmed, "modes").is_some_and(|a| a.is_empty()) {
            return Some(Self::Modes);
        }
        if let Some(arg) = parse_dot_bang_command(trimmed, "mode") {
            return Some(Self::Mode(arg));
        }
        if let Some(filter) = parse_dot_bang_command(trimmed, "maps") {
            return Some(Self::Maps(filter));
        }
        if let Some(arg) = parse_dot_bang_command(trimmed, "map") {
            return Some(Self::Map(arg));
        }
        if parse_dot_bang_command(trimmed, "next").is_some() {
            return Some(Self::Next);
        }
        if parse_dot_bang_command(trimmed, "help").is_some() {
            return Some(Self::Help);
        }
        None
    }

    pub fn parse_bytes(raw: &[u8]) -> Option<Self> {
        let cleaned = strip_myth2_font_codes(until_nul(raw));
        let decoded = mandrake_rec::mac_roman::decode(&cleaned);
        Self::parse(&decoded)
    }

    pub fn from_chat(chat: &Chat) -> Option<Self> {
        let text = extract_server_chat_text(chat)?;
        Self::parse(&text)
    }
}

pub fn parse_game_mode(raw: &str) -> Option<i16> {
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

pub fn parse_map_fourcc(raw: &str) -> Option<[u8; 4]> {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandPermission {
    Dedicated {
        owner_id: Option<u8>,
        has_controller: bool,
    },
    ClientHost {
        autohost: bool,
    },
}

impl CommandPermission {
    fn clear_when_no_guests(self) -> bool {
        matches!(self, Self::Dedicated { .. })
    }

    fn broadcast_controller_status(self) -> bool {
        matches!(self, Self::Dedicated { .. })
    }

    fn can_mutate(self, from: Option<u8>) -> bool {
        match self {
            Self::Dedicated { owner_id, .. } => match (owner_id, from) {
                (_, None) => true,
                (None, Some(_)) => true,
                (Some(oid), Some(f)) => f == oid,
            },
            Self::ClientHost { autohost } => from.is_none() || autohost,
        }
    }

    fn denial_line(self, what: &str) -> String {
        match self {
            Self::Dedicated { .. } => format!("Only the game owner can change {what}."),
            Self::ClientHost { .. } => format!("Only the game host can change {what}."),
        }
    }

    fn rotation_denial_line(self) -> &'static str {
        match self {
            Self::Dedicated { .. } => "Only the game owner can advance the map rotation.",
            Self::ClientHost { .. } => "Only the game host can advance the map rotation.",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandOutcome {
    pub changed: bool,
    pub meta_dirty: bool,
    pub plugins_dirty: bool,
    pub new_description: Option<GameDescription>,
    pub local_replies: Vec<String>,
}

pub trait RotationProvider {
    fn advance(
        &mut self,
        host: &mut Host,
        game_dir: &Path,
        policy: &Policy,
        bot_fill_max: &mut bool,
        now_ms: u64,
    ) -> Result<(GameDescription, String), String>;
}

pub struct HostCommandContext<'a> {
    pub game_dir: &'a Path,
    pub policy: &'a Policy,
    pub plugin_mode: PluginResolutionMode<'a>,
    pub permission: CommandPermission,
    pub bot_difficulty: &'a mut BotDifficulty,
    pub bot_fill_max: &'a mut bool,
    pub autohost: Option<&'a mut Autohost>,
    pub rotation: Option<&'a mut dyn RotationProvider>,
    pub now_ms: u64,
}

fn is_valid_guest_human(host: &Host, from: u8) -> bool {
    host.topology()
        .player(from)
        .is_some_and(|p| p.id != 0 && !is_bot_record(&p.data))
}

fn reply_private(
    host: &mut Host,
    from: Option<u8>,
    permission: CommandPermission,
    line: &str,
    outcome: &mut CommandOutcome,
) {
    match from {
        Some(id) => {
            let encoded = mandrake_rec::mac_roman::encode(line);
            host.chat_as_to(SERVER_NAME, ChatTo::Player(u16::from(id)), &encoded);
        }
        None => {
            outcome.local_replies.push(line.to_owned());
            if permission.broadcast_controller_status() {
                let encoded = mandrake_rec::mac_roman::encode(line);
                host.chat_as_to(SERVER_NAME, ChatTo::All, &encoded);
            }
        }
    }
}

fn reply_public(host: &mut Host, line: &str) {
    let encoded = mandrake_rec::mac_roman::encode(line);
    host.chat_as(SERVER_NAME, &encoded);
}

fn abort_autohost_if_active(host: &mut Host, autohost: Option<&mut Autohost>) {
    if let Some(ah) = autohost
        && let Some(AutohostAction::Say(text)) = ah.abort()
    {
        host.chat_as(autohost::NAME, text.as_bytes());
    }
}

pub fn handle_host_command(
    host: &mut Host,
    ctx: &mut HostCommandContext<'_>,
    from: Option<u8>,
    cmd: &HostTextCommand,
) -> CommandOutcome {
    match cmd {
        HostTextCommand::Bot(arg) => handle_bot_command(
            host,
            ctx.game_dir,
            ctx.policy,
            ctx.permission,
            ctx.bot_difficulty,
            ctx.bot_fill_max,
            from,
            arg,
            ctx.now_ms,
        ),
        HostTextCommand::Mode(arg) => handle_mode_command(
            host,
            ctx.game_dir,
            ctx.policy,
            ctx.permission,
            ctx.bot_fill_max,
            ctx.autohost.as_deref_mut(),
            from,
            arg,
            ctx.now_ms,
        ),
        HostTextCommand::Modes => handle_modes_command(host, ctx.permission, from),
        HostTextCommand::Map(arg) => handle_map_command(
            host,
            ctx.game_dir,
            ctx.policy,
            ctx.plugin_mode.clone(),
            ctx.permission,
            ctx.bot_fill_max,
            ctx.autohost.as_deref_mut(),
            from,
            arg,
            ctx.now_ms,
        ),
        HostTextCommand::Maps(filter) => handle_maps_command(
            host,
            ctx.game_dir,
            ctx.policy,
            ctx.permission,
            from,
            Some(filter.as_str()),
        ),
        HostTextCommand::Next => handle_next_command(
            host,
            ctx.game_dir,
            ctx.policy,
            ctx.permission,
            ctx.bot_fill_max,
            ctx.autohost.as_deref_mut(),
            ctx.rotation
                .as_mut()
                .map(|r| &mut **r as &mut dyn RotationProvider),
            from,
            ctx.now_ms,
        ),
        HostTextCommand::Help => handle_help_command(host, ctx.permission, from),
    }
}

pub fn handle_help_command(
    host: &mut Host,
    permission: CommandPermission,
    from: Option<u8>,
) -> CommandOutcome {
    let mut outcome = CommandOutcome::default();
    if let Some(f) = from
        && !is_valid_guest_human(host, f)
    {
        return outcome;
    }
    reply_private(host, from, permission, LOBBY_HELP_CHAT, &mut outcome);
    outcome
}

pub fn handle_modes_command(
    host: &mut Host,
    permission: CommandPermission,
    from: Option<u8>,
) -> CommandOutcome {
    let mut outcome = CommandOutcome::default();
    if let Some(f) = from
        && !is_valid_guest_human(host, f)
    {
        return outcome;
    }
    let current = game_type_name(host.lobby().description().parameters.game_type);
    let line = format!(
        "Current mode: {current}. Modes: bc, stb, lmoth, scav, rally, ctf, bop, ter, cap, koth, stampede, ass, hunt."
    );
    reply_private(host, from, permission, &line, &mut outcome);
    outcome
}

#[allow(clippy::too_many_arguments)]
pub fn handle_mode_command(
    host: &mut Host,
    game_dir: &Path,
    policy: &Policy,
    permission: CommandPermission,
    bot_fill_max: &mut bool,
    autohost: Option<&mut Autohost>,
    from: Option<u8>,
    arg: &str,
    now_ms: u64,
) -> CommandOutcome {
    let mut outcome = CommandOutcome::default();
    if let Some(f) = from
        && !is_valid_guest_human(host, f)
    {
        return outcome;
    }
    let trimmed = arg.trim();
    if trimmed.is_empty() || is_help_token(trimmed) {
        return handle_modes_command(host, permission, from);
    }
    if !permission.can_mutate(from) {
        let denial = permission.denial_line("the game mode");
        reply_private(host, from, permission, &denial, &mut outcome);
        return outcome;
    }
    let Some(mode_id) = parse_game_mode(trimmed) else {
        reply_private(
            host,
            from,
            permission,
            "Unknown mode. Modes: bc, stb, lmoth, scav, rally, ctf, bop, ter, cap, koth, stampede, ass, hunt (or 0-12).",
            &mut outcome,
        );
        return outcome;
    };
    let mut d = host.lobby().description().clone();
    d.parameters.game_type = mode_id;
    match validate_lobby_description(game_dir, policy, &d) {
        Ok(map_name) => {
            if !map_name.is_empty() {
                d.map_name = map_name;
            }
            if !policy.password.is_empty() {
                d.flags |= FLAG_PASSWORD;
            }
            host.set_options(d.clone());
            reconcile_bots_for_description(
                host,
                game_dir,
                &d,
                policy,
                bot_fill_max,
                now_ms,
                true,
                permission.clear_when_no_guests(),
            );
            abort_autohost_if_active(host, autohost);
            let name = game_type_name(mode_id);
            let line = format!("Game type set to {name}.");
            reply_public(host, &line);
            outcome.changed = true;
            outcome.meta_dirty = true;
            outcome.plugins_dirty = true;
            outcome.new_description = Some(d);
        }
        Err(err) => {
            let line = format!("Cannot set mode: {err}");
            reply_private(host, from, permission, &line, &mut outcome);
        }
    }
    outcome
}

pub fn handle_maps_command(
    host: &mut Host,
    game_dir: &Path,
    policy: &Policy,
    permission: CommandPermission,
    from: Option<u8>,
    filter: Option<&str>,
) -> CommandOutcome {
    const MAX_SHOWN: usize = 8;

    let mut outcome = CommandOutcome::default();
    if let Some(f) = from
        && !is_valid_guest_human(host, f)
    {
        return outcome;
    }
    let clean_filter = filter.map(str::trim).filter(|q| !q.is_empty());
    let maps = list_installed_multiplayer_maps(
        game_dir,
        policy,
        Some(host.lobby().description()),
        clean_filter,
    );
    let line = if maps.is_empty() {
        match clean_filter {
            Some(q) => format!("No multiplayer maps matching \"{q}\"."),
            None => "No multiplayer maps found.".to_owned(),
        }
    } else {
        let items: Vec<String> = maps
            .iter()
            .take(MAX_SHOWN)
            .map(|m| {
                let tag = String::from_utf8_lossy(&m.mesh.0);
                if m.name.is_empty() {
                    tag.into_owned()
                } else {
                    format!("{} ({tag})", m.name)
                }
            })
            .collect();
        let total = maps.len();
        let body = items.join(", ");
        match (clean_filter, total > MAX_SHOWN) {
            (None, false) => format!("Maps ({total}): {body}."),
            (None, true) => format!(
                "Maps ({total}, showing {MAX_SHOWN}): {body}, and {} more (use .maps <filter>).",
                total - MAX_SHOWN
            ),
            (Some(q), false) => format!("Maps matching \"{q}\" ({total}): {body}."),
            (Some(q), true) => format!(
                "Maps matching \"{q}\" ({total}, showing {MAX_SHOWN}): {body}, and {} more.",
                total - MAX_SHOWN
            ),
        }
    };
    reply_private(host, from, permission, &line, &mut outcome);
    outcome
}

fn resolve_unique_map_by_name(
    game_dir: &Path,
    policy: &Policy,
    active_description: &GameDescription,
    query: &str,
) -> Option<[u8; 4]> {
    let maps = list_installed_multiplayer_maps(game_dir, policy, Some(active_description), None);
    let distinct: BTreeSet<[u8; 4]> = maps
        .into_iter()
        .filter(|m| !m.name.is_empty() && m.name.trim().eq_ignore_ascii_case(query))
        .map(|m| m.mesh.0)
        .collect();
    if distinct.len() == 1 {
        distinct.into_iter().next()
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn handle_map_command(
    host: &mut Host,
    game_dir: &Path,
    policy: &Policy,
    plugin_mode: PluginResolutionMode<'_>,
    permission: CommandPermission,
    bot_fill_max: &mut bool,
    autohost: Option<&mut Autohost>,
    from: Option<u8>,
    arg: &str,
    now_ms: u64,
) -> CommandOutcome {
    let mut outcome = CommandOutcome::default();
    if let Some(f) = from
        && !is_valid_guest_human(host, f)
    {
        return outcome;
    }
    let trimmed = arg.trim();
    if trimmed.is_empty() || is_help_token(trimmed) {
        let desc = host.lobby().description();
        let fourcc = String::from_utf8_lossy(&desc.parameters.mesh);
        let map_name = decode_display_text(&desc.map_name);
        let line = if map_name.is_empty() {
            format!("Current map: {fourcc}. Use .map <4cc> (e.g. 85gi, 10ph, 50gu, 87lb).")
        } else {
            format!(
                "Current map: {map_name} ({fourcc}). Use .map <4cc> (e.g. 85gi, 10ph, 50gu, 87lb)."
            )
        };
        reply_private(host, from, permission, &line, &mut outcome);
        return outcome;
    }
    if !permission.can_mutate(from) {
        let denial = permission.denial_line("the map");
        reply_private(host, from, permission, &denial, &mut outcome);
        return outcome;
    }
    let current_desc = host.lobby().description();
    let Some(fourcc) = parse_map_fourcc(trimmed)
        .or_else(|| resolve_unique_map_by_name(game_dir, policy, current_desc, trimmed))
    else {
        reply_private(
            host,
            from,
            permission,
            "Usage: .map <4cc> (4-character map tag, e.g. 85gi, 10ph, 50gu, 87lb).",
            &mut outcome,
        );
        return outcome;
    };
    let mut d = current_desc.clone();
    d.parameters.mesh = fourcc;
    d.map_name = Vec::new();
    let resolved = resolve_plugins_for_target_map(game_dir, policy, plugin_mode, &mut d)
        .and_then(|()| validate_lobby_description(game_dir, policy, &d));
    match resolved {
        Ok(map_name) => {
            d.map_name = map_name;
            if !policy.password.is_empty() {
                d.flags |= FLAG_PASSWORD;
            }
            let display_name = decode_display_text(&d.map_name);
            let tag_str = String::from_utf8_lossy(&fourcc).into_owned();
            host.set_options(d.clone());
            reconcile_bots_for_description(
                host,
                game_dir,
                &d,
                policy,
                bot_fill_max,
                now_ms,
                true,
                permission.clear_when_no_guests(),
            );
            abort_autohost_if_active(host, autohost);
            let line = if display_name.is_empty() {
                format!("Map set to {tag_str}.")
            } else {
                format!("Map set to {display_name} ({tag_str}).")
            };
            reply_public(host, &line);
            outcome.changed = true;
            outcome.meta_dirty = true;
            outcome.plugins_dirty = true;
            outcome.new_description = Some(d);
        }
        Err(err) => {
            let line = format!("Cannot set map: {err}");
            reply_private(host, from, permission, &line, &mut outcome);
        }
    }
    outcome
}

#[allow(clippy::too_many_arguments)]
pub fn handle_next_command(
    host: &mut Host,
    game_dir: &Path,
    policy: &Policy,
    permission: CommandPermission,
    bot_fill_max: &mut bool,
    autohost: Option<&mut Autohost>,
    rotation: Option<&mut dyn RotationProvider>,
    from: Option<u8>,
    now_ms: u64,
) -> CommandOutcome {
    let mut outcome = CommandOutcome::default();
    if let Some(f) = from
        && !is_valid_guest_human(host, f)
    {
        return outcome;
    }
    if !permission.can_mutate(from) {
        let denial = permission.rotation_denial_line();
        reply_private(host, from, permission, denial, &mut outcome);
        return outcome;
    }
    let Some(rot) = rotation else {
        reply_private(
            host,
            from,
            permission,
            "No map rotation is configured.",
            &mut outcome,
        );
        return outcome;
    };
    match rot.advance(host, game_dir, policy, bot_fill_max, now_ms) {
        Ok((new_desc, summary)) => {
            abort_autohost_if_active(host, autohost);
            reply_public(host, &summary);
            outcome.changed = true;
            outcome.meta_dirty = true;
            outcome.plugins_dirty = true;
            outcome.new_description = Some(new_desc);
        }
        Err(err) => {
            let line = if err == "No map rotation is configured." {
                err
            } else {
                format!("Cannot advance rotation: {err}")
            };
            reply_private(host, from, permission, &line, &mut outcome);
        }
    }
    outcome
}

#[allow(clippy::too_many_arguments)]
pub fn handle_bot_command(
    host: &mut Host,
    game_dir: &Path,
    policy: &Policy,
    permission: CommandPermission,
    bot_difficulty: &mut BotDifficulty,
    bot_fill_max: &mut bool,
    from: Option<u8>,
    arg: &str,
    now_ms: u64,
) -> CommandOutcome {
    handle_bot_command_inner(
        host,
        game_dir,
        policy,
        permission,
        bot_difficulty,
        bot_fill_max,
        from,
        arg,
        now_ms,
    )
    .0
}

#[allow(clippy::too_many_arguments)]
pub fn try_handle_bot_command(
    host: &mut Host,
    game_dir: &Path,
    policy: &Policy,
    permission: CommandPermission,
    bot_difficulty: &mut BotDifficulty,
    bot_fill_max: &mut bool,
    from: Option<u8>,
    arg: &str,
    now_ms: u64,
) -> Result<CommandOutcome, String> {
    let (outcome, err) = handle_bot_command_inner(
        host,
        game_dir,
        policy,
        permission,
        bot_difficulty,
        bot_fill_max,
        from,
        arg,
        now_ms,
    );
    match err {
        Some(why) => Err(why),
        None => Ok(outcome),
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_bot_command_inner(
    host: &mut Host,
    game_dir: &Path,
    policy: &Policy,
    permission: CommandPermission,
    bot_difficulty: &mut BotDifficulty,
    bot_fill_max: &mut bool,
    from: Option<u8>,
    arg: &str,
    now_ms: u64,
) -> (CommandOutcome, Option<String>) {
    let mut outcome = CommandOutcome::default();
    if let Some(f) = from
        && !is_valid_guest_human(host, f)
    {
        return (outcome, Some(format!("no human player {f}")));
    }
    let kind = host.kind();
    if !bots_supported_for_kind(kind) {
        let msg = String::from_utf8_lossy(BOTS_MYTH2_ONLY_LINE).into_owned();
        reply_private(host, from, permission, &msg, &mut outcome);
        return (outcome, Some(msg));
    }
    let desc = host.lobby().description().clone();
    let before = host.bot_ids().len();
    let supported = bots_mode_supported(&desc);
    let current_max_bots = max_bots_for_lobby(host, game_dir, &desc, policy, host.bot_team_mode());
    let tokens: Vec<&str> = arg.split_whitespace().collect();
    if tokens.is_empty() || (tokens.len() == 1 && is_help_token(tokens[0])) {
        let line = format_bot_status_chat(
            before,
            current_max_bots,
            *bot_difficulty,
            host.bot_team_mode(),
        );
        reply_private(host, from, permission, &line, &mut outcome);
        return (outcome, None);
    }
    if !permission.can_mutate(from) {
        let msg = match permission {
            CommandPermission::Dedicated { .. } => {
                String::from_utf8_lossy(BOTS_OWNER_ONLY_LINE).into_owned()
            }
            CommandPermission::ClientHost { .. } => {
                String::from_utf8_lossy(BOTS_HOST_ONLY_LINE).into_owned()
            }
        };
        reply_private(host, from, permission, &msg, &mut outcome);
        return (outcome, Some(msg));
    }

    let mut count_arg: Option<BotCountArg> = None;
    let mut requested_diff: Option<BotDifficulty> = None;
    let mut requested_team: Option<BotTeamArg> = None;
    for &tok in &tokens {
        if let Some(c) = BotCountArg::parse(tok) {
            if count_arg.replace(c).is_some() {
                reply_private(host, from, permission, BOT_USAGE_CHAT, &mut outcome);
                return (outcome, Some(BOT_USAGE_CHAT.to_owned()));
            }
        } else if let Some(d) = BotDifficulty::parse(tok) {
            if requested_diff.replace(d).is_some() {
                reply_private(host, from, permission, BOT_USAGE_CHAT, &mut outcome);
                return (outcome, Some(BOT_USAGE_CHAT.to_owned()));
            }
        } else if let Some(t) = BotTeamArg::parse(tok) {
            if requested_team.replace(t).is_some() {
                reply_private(host, from, permission, BOT_USAGE_CHAT, &mut outcome);
                return (outcome, Some(BOT_USAGE_CHAT.to_owned()));
            }
        } else {
            reply_private(host, from, permission, BOT_USAGE_CHAT, &mut outcome);
            return (outcome, Some(BOT_USAGE_CHAT.to_owned()));
        }
    }

    let wants_clear_only = matches!(count_arg, Some(BotCountArg::Clear | BotCountArg::Exact(0)))
        && requested_diff.is_none()
        && requested_team.is_none();
    if !supported && !wants_clear_only {
        let msg = String::from_utf8_lossy(BOTS_UNSUPPORTED_MODE_LINE).into_owned();
        reply_private(host, from, permission, &msg, &mut outcome);
        return (outcome, Some(msg));
    }

    let teams_enabled = desc.parameters.options & TEAMS != 0;
    if requested_team == Some(BotTeamArg::Team) && !teams_enabled {
        let msg = String::from_utf8_lossy(BOTS_TEAMS_DISABLED_LINE).into_owned();
        reply_private(host, from, permission, &msg, &mut outcome);
        return (outcome, Some(msg));
    }

    let prev_team_mode = host.bot_team_mode();
    let new_team_mode = match requested_team {
        Some(BotTeamArg::Team) => true,
        Some(BotTeamArg::Ffa) => false,
        None => prev_team_mode,
    };
    let max_bots = max_bots_for_lobby(host, game_dir, &desc, policy, new_team_mode);

    let requested = match count_arg {
        Some(BotCountArg::Exact(n)) => n,
        Some(BotCountArg::Max) => max_bots,
        Some(BotCountArg::Clear) => 0,
        Some(BotCountArg::Add(delta)) => before.saturating_add(delta),
        Some(BotCountArg::Sub(delta)) => before.saturating_sub(delta),
        None => {
            if *bot_fill_max {
                max_bots
            } else if before == 0 && requested_diff.is_some() && max_bots >= 1 {
                1
            } else {
                before
            }
        }
    };

    let prev_diff = *bot_difficulty;
    if let Some(d) = requested_diff {
        *bot_difficulty = d;
    }
    let diff_changed = *bot_difficulty != prev_diff;
    host.set_bot_team_mode(new_team_mode);
    let team_changed = host.bot_team_mode() != prev_team_mode;

    let max_total = (desc.parameters.max_players.max(1) as usize).min(MAX_PLAYERS);
    let evict_cap = (non_bot_joined_count(host).max(1) + max_bots).min(max_total);
    let target = requested.min(max_bots);
    if target > 0 {
        host.set_bot_evict_cap(Some(evict_cap));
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
        let evict_cap = (non_bot_joined_count(host).max(1) + max_bots).min(max_total);
        host.set_bot_evict_cap(Some(evict_cap));
    }
    match count_arg {
        Some(BotCountArg::Max) => {
            *bot_fill_max = actual > 0;
        }
        Some(
            BotCountArg::Exact(_) | BotCountArg::Clear | BotCountArg::Add(_) | BotCountArg::Sub(_),
        ) => {
            *bot_fill_max = false;
        }
        None => {}
    }

    let teamed = host.bot_team_mode();
    let mode_str = if teamed { "team" } else { "ffa" };
    if requested > max_bots {
        let line = if teamed || team_changed {
            format!(
                "Bots set to {actual} ({}, {mode_str}, clamped to max {max_bots}).",
                bot_difficulty.as_str()
            )
        } else if requested_diff.is_some() {
            format!(
                "Bots set to {actual} ({}, clamped to max {max_bots}).",
                bot_difficulty.as_str()
            )
        } else {
            format!("Bots set to {actual} (clamped to max {max_bots}).")
        };
        if actual != before || diff_changed || team_changed {
            reply_public(host, &line);
        } else {
            reply_private(host, from, permission, &line, &mut outcome);
        }
    } else if actual != before {
        let line = if actual == 0 {
            String::from("Bots set to 0.")
        } else if teamed || team_changed {
            format!(
                "Bots set to {actual} ({}, {mode_str}).",
                bot_difficulty.as_str()
            )
        } else {
            format!("Bots set to {actual} ({}).", bot_difficulty.as_str())
        };
        reply_public(host, &line);
    } else if team_changed && diff_changed {
        let line = format!(
            "Bots set to {}, {mode_str} ({actual} / {max_bots} bots).",
            bot_difficulty.as_str()
        );
        reply_public(host, &line);
    } else if team_changed {
        let line = format!("Bot teams set to {mode_str} ({actual} / {max_bots} bots).");
        reply_public(host, &line);
    } else if diff_changed {
        let line = format!(
            "Bot difficulty set to {} ({actual} / {max_bots} bots).",
            bot_difficulty.as_str()
        );
        reply_public(host, &line);
    } else {
        let line = format_bot_status_chat(actual, max_bots, *bot_difficulty, teamed);
        reply_private(host, from, permission, &line, &mut outcome);
    }

    if actual > 0 {
        match permission {
            CommandPermission::Dedicated {
                owner_id: None,
                has_controller: false,
            }
            | CommandPermission::ClientHost { autohost: true } => {
                if actual > before || diff_changed || team_changed {
                    let has_unready_human = host.topology().joined().any(|p| {
                        p.id != 0 && !is_bot_record(&p.data) && !counts_ready(kind, p.data.ready)
                    });
                    if has_unready_human {
                        reply_public(host, BOT_READY_UP_AUTOHOST_CHAT);
                    }
                }
            }
            CommandPermission::Dedicated {
                owner_id: Some(owner_id),
                has_controller: false,
            } => {
                if actual > before {
                    let has_unready_guest = host.topology().joined().any(|p| {
                        p.id != 0
                            && p.id != u16::from(owner_id)
                            && !is_bot_record(&p.data)
                            && !counts_ready(kind, p.data.ready)
                    });
                    if has_unready_guest {
                        reply_public(host, BOT_READY_UP_OWNER_CHAT);
                    }
                }
            }
            CommandPermission::ClientHost { autohost: false } => {
                if actual > before {
                    let has_unready_guest = host.topology().joined().any(|p| {
                        p.id != 0 && !is_bot_record(&p.data) && !counts_ready(kind, p.data.ready)
                    });
                    if has_unready_guest {
                        reply_public(host, BOT_READY_UP_HOST_CHAT);
                    }
                }
            }
            CommandPermission::Dedicated {
                has_controller: true,
                ..
            } => {}
        }
    }

    let roster_changed = actual != before || team_changed;
    outcome.changed = roster_changed || diff_changed;
    outcome.meta_dirty = roster_changed;
    (outcome, None)
}
