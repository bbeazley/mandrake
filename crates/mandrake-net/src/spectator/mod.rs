//! Out-of-band spectator relay protocol (M2SP v1).

#[cfg(not(target_arch = "wasm32"))]
pub mod client;
pub mod wire;

#[cfg(not(target_arch = "wasm32"))]
pub use client::{
    SpectatorClient, SpectatorClientError, read_client_hello, read_frame_blocking, write_frame,
};
pub use mandrake_common::invite_url::DEFAULT_SPECTATOR_PORT;
pub use wire::{
    FRAME_HEADER_BYTES, MAX_BUFFER_BYTES, MAX_COMMAND_PAYLOAD_BYTES, MAX_COMMANDS_PER_BATCH,
    MAX_FRAME_BYTES, MAX_LOBBY_PLAYERS, MAX_MAP_NAME_LEN, MAX_NEW_GAME_DATA_BYTES,
    MAX_PASSWORD_LEN, MAX_PLAYER_NAME_LEN, MAX_PLUGIN_NAME_LEN, MAX_PLUGIN_URL_LEN, MAX_PLUGINS,
    MAX_REASON_LEN, MAX_SERVER_NAME_LEN, MAX_TEAM_NAME_LEN, MAX_VETS_BYTES, SPECTATOR_MAGIC,
    SPECTATOR_PROTOCOL_VERSION, SpectatorCommand, SpectatorFrameSplitter, SpectatorLobbyPlayer,
    SpectatorMessage, SpectatorPluginRef, SpectatorWelcome, SpectatorWireError, decode_frame,
    encode_frame,
};
