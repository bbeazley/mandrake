pub mod autohost;
pub mod bot_driver;
pub mod capacity;
pub mod commands;
pub mod metaserver;
pub mod plugins;

pub use autohost::{
    AUTOHOST_RESTART, AUTOHOST_RESTART_LINE, Action as AutohostAction, Autohost,
    POSTGAME_ANNOUNCE_DELAY, PostgameAction, PostgameAutohost, Seat, counts_ready, seats_from_host,
};
pub use bot_driver::HostBotDriver;
pub use capacity::{
    Policy, PolicyKind, active_human_count, active_human_team_count, bots_mode_supported,
    bots_supported_for_kind, effective_playable_cap, effective_playable_cap_for_policy,
    guest_human_count, host_seat_is_observer, m3_map_army_slots, map_army_slots,
    map_army_slots_for_policy, max_bots_for_lobby, non_bot_joined_count, playable_seat_cap,
    reconcile_bots_for_description, tfl_map_army_slots,
};
pub use commands::{
    BOT_COLORS, BOT_NAMES, BOT_READY_UP_AUTOHOST_CHAT, BOT_READY_UP_HOST_CHAT,
    BOT_READY_UP_OWNER_CHAT, BOT_USAGE_CHAT, BOT_WELCOME_CHAT, BOTS_HOST_ONLY_LINE,
    BOTS_MYTH2_ONLY_LINE, BOTS_OWNER_ONLY_LINE, BOTS_REMOVED_MODE_LINE, BOTS_TEAMS_DISABLED_LINE,
    BOTS_UNSUPPORTED_MODE_LINE, BotCountArg, BotTeamArg, CLIENT_HOST_WELCOME_CHAT, CommandOutcome,
    CommandPermission, HostCommandContext, HostTextCommand, LOBBY_HELP_CHAT, RotationProvider,
    SERVER_NAME, boot_player_or_bot, format_bot_status_chat, handle_bot_command,
    handle_help_command, handle_host_command, handle_map_command, handle_maps_command,
    handle_mode_command, handle_modes_command, handle_next_command, next_bot_appearance,
    parse_bot_chat_command, parse_game_mode, parse_help_chat_command, parse_map_chat_command,
    parse_map_fourcc, parse_maps_chat_command, parse_mode_chat_command, parse_next_chat_command,
    try_handle_bot_command,
};
pub use metaserver::{metaserver_game_snapshot, metaserver_player_ids};
pub use plugins::{
    MapSummary, PluginListError, PluginResolutionMode, RoomPluginRef, find_tfl_plugin,
    list_installed_multiplayer_maps, resolve_m3_plugin_list, resolve_myth2_plugin_list,
    resolve_plugins_for_target_map, sync_host_endpoint_peer_plugins, sync_host_peer_plugins,
    validate_lobby_description,
};
