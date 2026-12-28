use std::path::Path;

use mandrake_host::{
    CommandOutcome, CommandPermission, HostCommandContext, HostTextCommand, PluginResolutionMode,
    RotationProvider, handle_host_command, resolve_plugins_for_target_map, try_handle_bot_command,
    validate_lobby_description,
};
use mandrake_net::endpoint::{Endpoint, Host};
use mandrake_net::game_description::{FLAG_PASSWORD, GameDescription};
use tracing::{info, warn};

pub(crate) use mandrake_host::commands::parse_bot_chat_command;
#[cfg(test)]
pub(crate) use mandrake_host::commands::{
    BOT_COLORS, BOT_NAMES, BotCountArg, format_bot_status_chat, parse_game_mode,
    parse_help_chat_command, parse_map_chat_command, parse_map_fourcc, parse_mode_chat_command,
    parse_next_chat_command,
};

use crate::autohost::Autohost;
use crate::config::{Config, DEFAULT_MYTH2_GAME_TYPE, DEFAULT_MYTH2_TIME_LIMIT_MINUTES};
use crate::owner::{Owner, Policy};
use crate::server::Server;

struct ServerRotation<'a> {
    config: &'a Config,
    rotation_index: &'a mut usize,
}

impl RotationProvider for ServerRotation<'_> {
    fn advance(
        &mut self,
        host: &mut Host,
        game_dir: &Path,
        policy: &Policy,
        bot_fill_max: &mut bool,
        now_ms: u64,
    ) -> Result<(GameDescription, String), String> {
        let len = self.config.game.rotation.len();
        if len == 0 {
            return Err("No map rotation is configured.".to_owned());
        }
        let next_idx = (*self.rotation_index + 1) % len;
        apply_rotation_entry(
            self.config,
            self.rotation_index,
            host,
            game_dir,
            policy,
            bot_fill_max,
            now_ms,
            next_idx,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_rotation_entry(
    config: &Config,
    rotation_index: &mut usize,
    host: &mut Host,
    game_dir: &Path,
    policy: &Policy,
    bot_fill_max: &mut bool,
    now_ms: u64,
    next_idx: usize,
) -> Result<(GameDescription, String), String> {
    let entry = config.game.rotation[next_idx].clone();
    let game_type = entry
        .game_type
        .or(config.game.game_type)
        .unwrap_or(DEFAULT_MYTH2_GAME_TYPE);
    let time_limit_minutes = entry
        .time_limit_minutes
        .or(config.game.time_limit_minutes)
        .unwrap_or(DEFAULT_MYTH2_TIME_LIMIT_MINUTES);
    let mut d = host.lobby().description().clone();
    d.parameters.mesh = entry.map;
    d.parameters.game_type = game_type;
    d.parameters.time_limit = time_limit_minutes.saturating_mul(1800);
    d.map_name = Vec::new();
    if config.game.description_file.is_none()
        || entry.plugins.is_some()
        || !config.game.plugins.is_empty()
    {
        let plugins_dir = config.effective_plugins_dir();
        resolve_plugins_for_target_map(
            game_dir,
            policy,
            PluginResolutionMode::Configured {
                plugins_dir: &plugins_dir,
                configured_plugins: &config.game.plugins,
                explicit_plugins: entry.plugins.as_deref(),
            },
            &mut d,
        )?;
    }
    let map_name = validate_lobby_description(game_dir, policy, &d)?;
    *rotation_index = next_idx;
    d.map_name = map_name;
    if config.game.password.is_empty() {
        d.flags &= !FLAG_PASSWORD;
    } else {
        d.flags |= FLAG_PASSWORD;
    }
    let display_name = mandrake_host::plugins::decode_display_text(&d.map_name);
    let tag_str = String::from_utf8_lossy(&entry.map).into_owned();
    let mode_name = crate::bot::game_type_name(game_type);
    host.set_options(d.clone());
    crate::owner::reconcile_bots_for_description_with_fill(
        host,
        game_dir,
        &d,
        policy,
        bot_fill_max,
        now_ms,
        true,
    );
    let summary = if display_name.is_empty() {
        format!("Next map: {tag_str}, {mode_name}.")
    } else {
        format!("Next map: {display_name} ({tag_str}), {mode_name}.")
    };
    Ok((d, summary))
}

impl Server {
    pub(super) fn run_lobby_host_command(
        &mut self,
        host: &mut Host,
        owner: &Owner,
        autohost: Option<&mut Autohost>,
        from: Option<u8>,
        cmd: &HostTextCommand,
        now_ms: u64,
    ) -> CommandOutcome {
        let policy = self.policy();
        let plugins_dir = self.config.effective_plugins_dir();
        let permission = CommandPermission::Dedicated {
            owner_id: owner.id(),
            has_controller: self.control.is_some(),
        };
        let mut rotation = ServerRotation {
            config: &self.config,
            rotation_index: &mut self.rotation_index,
        };
        let mut ctx = HostCommandContext {
            game_dir: &self.game_dir,
            policy: &policy,
            plugin_mode: PluginResolutionMode::Configured {
                plugins_dir: &plugins_dir,
                configured_plugins: &self.config.game.plugins,
                explicit_plugins: None,
            },
            permission,
            bot_difficulty: &mut self.bot_difficulty,
            bot_fill_max: &mut self.bot_fill_max,
            autohost,
            rotation: Some(&mut rotation),
            now_ms,
        };
        let outcome = handle_host_command(host, &mut ctx, from, cmd);
        if let Some(ref d) = outcome.new_description {
            self.description = d.clone();
            self.set_password_flag();
        }
        outcome
    }

    #[cfg(test)]
    pub(super) fn handle_lobby_map_chat(
        &mut self,
        host: &mut Host,
        owner: &Owner,
        autohost: &mut Autohost,
        from: u8,
        arg: &str,
    ) -> bool {
        self.run_lobby_host_command(
            host,
            owner,
            Some(autohost),
            Some(from),
            &HostTextCommand::Map(arg.to_owned()),
            0,
        )
        .changed
    }

    #[cfg(test)]
    pub(crate) fn advance_rotation(&mut self, host: &mut Host) -> Result<String, String> {
        let policy = self.policy();
        let mut rotation = ServerRotation {
            config: &self.config,
            rotation_index: &mut self.rotation_index,
        };
        let (new_desc, summary) =
            rotation.advance(host, &self.game_dir, &policy, &mut self.bot_fill_max, 0)?;
        self.description = new_desc;
        self.set_password_flag();
        Ok(summary)
    }

    pub(crate) fn auto_advance_rotation(&mut self, endpoint: &mut Endpoint) {
        let len = self.config.game.rotation.len();
        if len == 0 {
            return;
        }
        let policy = self.policy();
        let start_idx = self.rotation_index;
        let host = endpoint.as_host_mut().expect("a host");
        for step in 1..=len {
            let candidate_idx = (start_idx + step) % len;
            match apply_rotation_entry(
                &self.config,
                &mut self.rotation_index,
                host,
                &self.game_dir,
                &policy,
                &mut self.bot_fill_max,
                0,
                candidate_idx,
            ) {
                Ok((new_desc, summary)) => {
                    self.description = new_desc;
                    self.set_password_flag();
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

    pub(super) fn handle_lobby_bot_command(
        &mut self,
        host: &mut Host,
        owner: &Owner,
        from: Option<u8>,
        arg: &str,
        now_ms: u64,
    ) -> Result<bool, String> {
        info!("lobby: bot command from player {from:?}: {arg:?}");
        let policy = self.policy();
        let permission = CommandPermission::Dedicated {
            owner_id: owner.id(),
            has_controller: self.control.is_some(),
        };
        try_handle_bot_command(
            host,
            &self.game_dir,
            &policy,
            permission,
            &mut self.bot_difficulty,
            &mut self.bot_fill_max,
            from,
            arg,
            now_ms,
        )
        .map(|outcome| outcome.meta_dirty)
    }
}
