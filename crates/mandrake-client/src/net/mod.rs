pub(crate) mod connect;
pub(crate) mod download;
pub(crate) mod headless;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod host_runtime;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod host_runtime_tests;
pub(crate) mod invite;
pub(crate) mod lobby_cli;
pub(crate) mod menu_common;
pub mod metaserver;
mod orders;
pub(crate) mod play;
pub(crate) mod save;

#[cfg(test)]
mod tests;

use crate::game_speed::{GameSpeed, NetGate};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use connect::{
    Connecting, MAX_PENDING_PROXY_PEERS, PendingProxyPeer, proxy_target_allowed,
};
pub(crate) use connect::{join_request_for, resolve};
pub(crate) use headless::{run_headless_host, run_headless_join};
pub(crate) use lobby_cli::{
    Lobbied, host_and_wait, host_game_description, host_lobby_with_mode, host_overrides,
    join_and_wait, join_lobby,
};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use lobby_cli::{host_lobby, join_lobby_for_game};
use mandrake_sim::Simulation;
pub(crate) use play::NetPlay;

pub(crate) const NETWORKING_STRINGS: mandrake_common::FourCC = mandrake_common::FourCC(*b"inmn");
pub(crate) const STRING_PLAYER_LEFT: usize = 7;
pub(crate) const INTERNAL_STRINGS: mandrake_common::FourCC = mandrake_common::FourCC(*b"inns");
pub(crate) const STRING_HOST_LOST: usize = 20;
pub(crate) const CATCH_UP_TICKS: u32 = 30;

mandrake_session::net_sim_adapters!(pub(crate), Simulation, GameSpeed, NetGate);

pub(crate) fn machine_ticks() -> u32 {
    mandrake_session::net_game::machine_ticks(
        crate::clock::SystemTime::now()
            .duration_since(crate::clock::UNIX_EPOCH)
            .unwrap_or_default(),
    )
}

fn archive_string_list(archive: &std::path::Path, id: mandrake_common::FourCC) -> Vec<Vec<u8>> {
    archive
        .parent()
        .and_then(std::path::Path::parent)
        .map(|game_dir| string_list(game_dir, id))
        .unwrap_or_default()
}

pub(crate) fn networking_strings(archive: &std::path::Path) -> Vec<Vec<u8>> {
    archive_string_list(archive, NETWORKING_STRINGS)
}

pub(crate) fn internal_strings(archive: &std::path::Path) -> Vec<Vec<u8>> {
    archive_string_list(archive, INTERNAL_STRINGS)
}

pub(crate) fn string_list(game_dir: &std::path::Path, id: mandrake_common::FourCC) -> Vec<Vec<u8>> {
    string_list_with_metaserver(game_dir, id, None)
}

pub(crate) fn string_list_with_metaserver(
    game_dir: &std::path::Path,
    id: mandrake_common::FourCC,
    metaserver: Option<&str>,
) -> Vec<Vec<u8>> {
    let tags = mandrake_tag::mesh_links::CampaignTags::open_with_options(game_dir, metaserver, &[]);
    tags.base_search()
        .get(mandrake_common::FourCC(*b"stli"), id)
        .map(|raw| crate::unit_info::string_list(&raw))
        .unwrap_or_default()
}

pub(crate) fn networking_string(strings: &[Vec<u8>], index: usize, arg: &[u8]) -> Vec<u8> {
    let text = strings.get(index).cloned().unwrap_or_default();
    match text.windows(2).position(|w| w == b"%s") {
        Some(at) => [&text[..at], arg, &text[at + 2..]].concat(),
        None => text,
    }
}

pub(crate) fn dropped_players(sim: &Simulation) -> Vec<usize> {
    sim.commands_by_tick
        .get(&sim.current_tick)
        .into_iter()
        .flatten()
        .filter(|c| c.command_type == mandrake_rec::CommandType::DropPlayer)
        .map(|c| usize::from(sim.command_player(c.player_index)))
        .collect()
}

pub(crate) fn chats(sim: &Simulation) -> Vec<(i16, u16, Vec<u8>)> {
    sim.commands_by_tick
        .get(&sim.current_tick)
        .into_iter()
        .flatten()
        .filter(|c| c.command_type == mandrake_rec::CommandType::Chat)
        .filter_map(|c| {
            let (flags, text) = crate::command_bar::chat_command_parts(&c.raw_payload)?;
            let player = sim.command_player(c.player_index);
            Some((i16::from(player as i8), flags, text.to_vec()))
        })
        .collect()
}

pub(crate) fn chat_shown(sim: &Simulation, sender: i16, flags: u16) -> (bool, Option<u16>) {
    let mode = sim.engine.mode;
    let local_team = sim.engine.local_team();
    let sender_team = usize::try_from(sender)
        .ok()
        .and_then(|s| sim.engine.players.players.get(s))
        .map_or(-1, |p| i16::from(p.team));

    let team = flags & 1 != 0;
    let shown = !team || mode == 0 || (mode == 1 && local_team == -1) || sender_team == local_team;
    if !shown {
        return (false, None);
    }
    let options = sim.game_setup.as_ref().map_or(0, |g| g.options);
    let sound = (mode != 0).then(|| {
        let tfl_co_op =
            mandrake_common::game_options::TFL | mandrake_common::game_options::COOPERATIVE;
        if options & tfl_co_op == tfl_co_op && mode == 1 {
            0x15
        } else {
            0x15 + u16::from(team)
        }
    });
    (true, sound)
}
