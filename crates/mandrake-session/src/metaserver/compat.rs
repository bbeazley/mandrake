use mandrake_net::game_description::{GAME_NAME_MAX, GameDescription, Plugin};
use mandrake_net::game_kind::GameKind;
use mandrake_net::metaserver::wire::{
    MetaserverGameBlob, PLAYER_FLAG_SPECIAL_RANK, PlayerAuxData, message_code,
};
use mandrake_net::player_data::until_nul;

use super::config::{GAME_FLAG_CLOSED, GAME_FLAG_IN_PROGRESS, SPECIAL_MAX_RANK};
use super::types::{GameIncompatibility, RoomGame};
use crate::net::{
    DataChecksums, TflExternalPlugin, description_valid, invalid_game_text, missing_plugins,
};
use crate::text::Text;

pub(super) fn effective_rank_icon(aux: &PlayerAuxData) -> i16 {
    if aux.flags & PLAYER_FLAG_SPECIAL_RANK != 0 {
        SPECIAL_MAX_RANK
    } else {
        aux.caste_icon as i16
    }
}

pub fn normalized_wire_game_name(raw: &[u8]) -> &[u8] {
    let trimmed = until_nul(raw);
    &trimmed[..trimmed.len().min(GAME_NAME_MAX - 1)]
}

pub(super) fn find_startup_join_game(
    games: &[RoomGame],
    game_kind: GameKind,
    host_user_id: Option<u32>,
    game_name: Option<&Text>,
) -> Option<u32> {
    let target_uid = host_user_id.filter(|&id| id != 0);
    if let Some(uid) = target_uid
        && let Some(game) = games
            .iter()
            .find(|g| g.creating_player_id == uid && GameKind::of(&g.description) == game_kind)
            .or_else(|| games.iter().find(|g| g.creating_player_id == uid))
    {
        return Some(game.game_id);
    }
    if let Some(target_name) = game_name {
        let wanted = normalized_wire_game_name(&target_name.0);
        if !wanted.is_empty() {
            let allow_any_creator = target_uid.is_none();
            let matches_name = |g: &&RoomGame| {
                (allow_any_creator || g.creating_player_id == 0)
                    && normalized_wire_game_name(&g.description.game_name)
                        .eq_ignore_ascii_case(wanted)
            };
            if let Some(game) = games
                .iter()
                .find(|g| matches_name(g) && GameKind::of(&g.description) == game_kind)
                .or_else(|| games.iter().find(matches_name))
            {
                return Some(game.game_id);
            }
        }
    }
    None
}

pub fn build_hosted_game_blob(
    description: &GameDescription,
    room_id: i16,
    game_kind: GameKind,
    locked: bool,
    in_progress: bool,
) -> MetaserverGameBlob {
    let mut blob =
        MetaserverGameBlob::from_game_description_for_kind(description, room_id, game_kind);
    if locked {
        blob.flags |= GAME_FLAG_CLOSED;
    } else {
        blob.flags &= !GAME_FLAG_CLOSED;
    }
    if in_progress {
        blob.flags |= GAME_FLAG_IN_PROGRESS;
    } else {
        blob.flags &= !GAME_FLAG_IN_PROGRESS;
    }
    blob
}

pub fn check_game_compatibility(
    description: &GameDescription,
    game_kind: GameKind,
    installed_plugins: &[Plugin],
    foundation_checksum: u32,
) -> Option<GameIncompatibility> {
    check_game_compatibility_with_tfl(
        description,
        game_kind,
        installed_plugins,
        foundation_checksum,
        [foundation_checksum, mandrake_net::tfl::NO_PLUGIN],
        &[],
    )
}

pub fn check_game_compatibility_with_tfl(
    description: &GameDescription,
    game_kind: GameKind,
    installed_plugins: &[Plugin],
    foundation_checksum: u32,
    tfl_data: DataChecksums,
    tfl_external_plugins: &[TflExternalPlugin],
) -> Option<GameIncompatibility> {
    let theirs = GameKind::of(description);
    if theirs != game_kind {
        return Some(GameIncompatibility::OtherGame(theirs));
    }
    match game_kind {
        GameKind::Myth2 => {
            if !description_valid(description) {
                return Some(GameIncompatibility::VersionMismatch(invalid_game_text(
                    description,
                    installed_plugins,
                )));
            }
            if foundation_checksum != 0 && description.foundation_checksum != foundation_checksum {
                return Some(GameIncompatibility::FoundationChecksumMismatch {
                    expected: foundation_checksum,
                    actual: description.foundation_checksum,
                });
            }
            let missing = missing_plugins(description, installed_plugins);
            if !missing.is_empty() {
                return Some(GameIncompatibility::MissingPlugins(missing));
            }
            None
        }
        GameKind::Tfl => {
            let host_archive = mandrake_net::tfl::archive_checksum(description);
            if tfl_data[0] != 0 && host_archive != tfl_data[0] {
                return Some(GameIncompatibility::FoundationChecksumMismatch {
                    expected: tfl_data[0],
                    actual: host_archive,
                });
            }
            let host_plugin = description.field_230;
            let have_plugin = host_plugin == tfl_data[1]
                || tfl_external_plugins
                    .iter()
                    .any(|p| p.checksum == host_plugin);
            if !have_plugin {
                return Some(GameIncompatibility::TflPluginMismatch {
                    host: host_plugin,
                    ours: tfl_data[1],
                });
            }
            None
        }
        GameKind::Myth3 => {
            if foundation_checksum != 0 && description.foundation_checksum != foundation_checksum {
                return Some(GameIncompatibility::FoundationChecksumMismatch {
                    expected: foundation_checksum,
                    actual: description.foundation_checksum,
                });
            }
            let missing = missing_plugins(description, installed_plugins);
            if !missing.is_empty() {
                return Some(GameIncompatibility::MissingPlugins(missing));
            }
            None
        }
    }
}

pub(super) fn default_message_for_code(code: u32) -> &'static [u8] {
    match code {
        message_code::SERVER_DOWN => b"The metaserver is temporarily down.",
        message_code::OLD_VERSION => b"Your game version is too old for this metaserver.",
        message_code::BAD_AUTH => b"Incorrect login or password.",
        message_code::INVALID_TOKEN | message_code::ALREADY_LOGGED_IN => {
            b"Account is already logged in."
        }
        message_code::ROOM_FULL => b"The room is full.",
        message_code::ACCOUNT_LOCKED => b"This account is locked.",
        message_code::UNSUPPORTED_SERVER => b"Unsupported metaserver version.",
        message_code::GUEST_NOT_ALLOWED => b"Guest logins are not allowed on this server.",
        message_code::GUEST_NAME_TAKEN => b"That guest name is already in use.",
        _ => b"Metaserver error.",
    }
}
