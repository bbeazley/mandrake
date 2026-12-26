use std::ffi::OsString;

use crate::bagrada_api::types::{MAX_INBOUND_NAME_CHARS, sanitize_inbound_str};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MetaserverLaunchIntent<'a> {
    EnterRoom {
        room_id: i16,
    },
    HostGame {
        room_id: i16,
    },
    JoinGame {
        room_id: i16,
        host_user_id: Option<u32>,
        game_name: Option<&'a str>,
    },
}

pub fn sanitize_metaserver_game_arg(raw: &str) -> Option<String> {
    let stripped = sanitize_inbound_str(raw, MAX_INBOUND_NAME_CHARS);
    let trimmed = stripped.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub fn build_metaserver_room_args(room_id: i16) -> Vec<OsString> {
    vec![OsString::from(format!("--metaserver-room={room_id}"))]
}

pub fn build_metaserver_host_args(room_id: i16) -> Vec<OsString> {
    vec![
        OsString::from(format!("--metaserver-room={room_id}")),
        OsString::from("--metaserver-host-game"),
    ]
}

pub fn build_metaserver_join_args(
    room_id: i16,
    host_user_id: Option<u32>,
    game_name: Option<&str>,
) -> Vec<OsString> {
    let mut args = build_metaserver_room_args(room_id);
    if let Some(uid) = host_user_id.filter(|&id| id > 0) {
        args.push(OsString::from(format!("--metaserver-join-host={uid}")));
    }
    if let Some(clean_name) = game_name.and_then(sanitize_metaserver_game_arg) {
        args.push(OsString::from(format!(
            "--metaserver-join-game={clean_name}"
        )));
    }
    args
}

pub fn build_metaserver_launch_args(intent: MetaserverLaunchIntent<'_>) -> Vec<OsString> {
    match intent {
        MetaserverLaunchIntent::EnterRoom { room_id } => build_metaserver_room_args(room_id),
        MetaserverLaunchIntent::HostGame { room_id } => build_metaserver_host_args(room_id),
        MetaserverLaunchIntent::JoinGame {
            room_id,
            host_user_id,
            game_name,
        } => build_metaserver_join_args(room_id, host_user_id, game_name),
    }
}
