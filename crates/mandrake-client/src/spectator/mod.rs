#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod m3;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod myth2;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod session;
#[cfg(test)]
mod tests;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod tfl;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use session::{SpectatorMatchStart, SpectatorSession};

use mandrake_net::game_kind::GameKind;
use mandrake_net::spectator::SpectatorLobbyPlayer;

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpectatorPhase {
    WaitingForMatch,
    BufferingDelay { remaining_ticks: u32 },
    CatchingUp { current_tick: u32, target_tick: u32 },
    Live,
    MatchEnded,
    Disconnected(String),
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpectatorLobbySnapshot {
    pub map_name: String,
    pub game_type: i16,
    pub players: Vec<SpectatorLobbyPlayer>,
    pub waiting_reason: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpectatorStatus {
    pub server_name: String,
    pub game_kind: GameKind,
    pub phase: SpectatorPhase,
    pub delay_ticks: u32,
    pub horizon_tick: u32,
    pub current_tick: u32,
    pub lobby_status: Option<SpectatorLobbySnapshot>,
    pub match_id: Option<u32>,
}

#[allow(dead_code)]
pub(crate) fn game_from_kind(kind: GameKind) -> mandrake_tag::tfl::Game {
    match kind {
        GameKind::Myth2 => mandrake_tag::tfl::Game::Myth2,
        GameKind::Tfl => mandrake_tag::tfl::Game::Tfl,
        GameKind::Myth3 => mandrake_tag::tfl::Game::Myth3,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn run(args: &crate::args::Args, session: SpectatorSession) -> anyhow::Result<()> {
    match session.game_kind() {
        GameKind::Myth2 => myth2::run(args, session),
        GameKind::Tfl => {
            let game_dir = crate::tfl_game::chosen_game(args)
                .1
                .unwrap_or_else(crate::tfl_map::default_tfl_dir);
            tfl::run(args, &game_dir, session)
        }
        GameKind::Myth3 => {
            let game_dir = crate::tfl_game::chosen_game(args)
                .1
                .unwrap_or_else(mandrake_common::data_dirs::myth3_dir);
            m3::run(args, &game_dir, session)
        }
    }
}
