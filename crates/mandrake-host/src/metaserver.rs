use mandrake_net::endpoint::Host;
use mandrake_net::game_description::{FLAG_CLOSED, FLAG_PASSWORD, GameDescription};
use mandrake_net::ours::is_bot_record;

use crate::capacity::{guest_human_count, non_bot_joined_count};

pub fn metaserver_game_snapshot(host: &Host, has_password: bool) -> (GameDescription, bool) {
    let mut desc = host.lobby().description().clone();
    let non_bot_occupied = non_bot_joined_count(host).max(1);
    let advertised_players = if host.is_dedicated() {
        guest_human_count(host)
    } else {
        non_bot_occupied
    };
    desc.player_count = advertised_players.min(u8::MAX as usize) as u8;
    if has_password {
        desc.flags |= FLAG_PASSWORD;
    } else {
        desc.flags &= !FLAG_PASSWORD;
    }
    let has_open_or_replaceable_seat = non_bot_occupied < host.topology().effective_limit();
    let locked = !host.topology().accepting() || !has_open_or_replaceable_seat;
    if locked {
        desc.flags |= FLAG_CLOSED;
    } else {
        desc.flags &= !FLAG_CLOSED;
    }
    (desc, locked)
}

pub fn metaserver_player_ids(host: &Host) -> Vec<u32> {
    host.topology()
        .joined()
        .filter(|p| !is_bot_record(&p.data) && p.data.metaserver != 0 && p.data.metaserver_id > 0)
        .map(|p| p.data.metaserver_id as u32)
        .collect()
}
