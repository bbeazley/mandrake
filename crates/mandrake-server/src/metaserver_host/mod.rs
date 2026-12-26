use std::net::IpAddr;
use std::time::Duration;

mod connection;
mod proxy_dial;
mod scoring;
#[cfg(test)]
mod tests;

pub use connection::{DedicatedMetaserver, next_backoff};
pub use mandrake_net::is_private_or_special_ip;
pub use mandrake_session::metaserver_scoring::{
    MetaserverRecordingStream, RECORDING_HEADER_CHUNK_SIZE, player_records_from_new_game,
};
pub use scoring::{
    build_hosted_game_blob, build_hosted_game_blob_for_kind, game_player_teams_from_m3_sim,
    game_player_teams_from_sim, game_player_teams_from_tfl_sim, game_score_from_m3_sim,
    game_score_from_m3_sim_with_dropped, game_score_from_sim, game_score_from_tfl_sim,
    m3_game_player_teams_from_parts, m3_game_score_from_parts,
};

pub const INITIAL_RECONNECT_BACKOFF: Duration = Duration::from_secs(2);
pub const MAX_RECONNECT_BACKOFF: Duration = Duration::from_secs(60);
pub const MAX_PENDING_PROXY_DIALS: usize = 8;

pub(super) const METASERVER_DIAL_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const MAX_PROXY_DIAL_ADDRS: usize = 4;
pub(super) const MAX_METASERVER_READ_BYTES_PER_POLL: usize = 128 * 1024;
pub(super) const RECORDING_STREAM_ROOM_MASK: u16 = 3;

pub fn proxy_target_allowed(ip: IpAddr, allow_private: bool) -> bool {
    allow_private || !is_private_or_special_ip(ip)
}
