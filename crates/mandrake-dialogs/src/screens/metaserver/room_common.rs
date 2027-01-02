use mandrake_net::game_kind::{
    M3_GAMEPLAY_VERSION, TFL_GAMEPLAY_VERSION, TFL_METASERVER_VERSION_RANGE,
};
use mandrake_net::gameplay::{gameplay_version_from_version_id, gameplay_version_to_string};
use mandrake_session::metaserver::{
    GameIncompatibility, MetaserverRoom, PLAYER_FLAG_ADMIN, RoomChatKind, RoomChatLine, RoomEntry,
    RoomGame, RoomPlayer, RoomTab, SearchPlayerResult,
};
use mandrake_session::{MetaserverAction, Text};

use super::INMS;
use crate::controls::game_list::GameRow;
use crate::controls::list::List;
use crate::controls::lobby_rows::PlayerRow;
use crate::controls::room_popup::RoomPopupEntry;
use crate::core::Dialog;
use crate::resources::Resources;
use crate::screens::lobby::until_nul;
use crate::screens::net_player::split_colors;

const MINUTE_TICKS: i32 = 1800;

pub(crate) struct RoomActionLabels {
    pub mute: Vec<u8>,
    pub unmute: Vec<u8>,
    pub buddy: Vec<u8>,
    pub not_buddy: Vec<u8>,
}

impl RoomActionLabels {
    pub fn from_indices(
        res: &mut Resources,
        mute_idx: usize,
        unmute_idx: usize,
        buddy_idx: usize,
        not_buddy_idx: usize,
    ) -> Self {
        Self {
            mute: non_empty(res.string_line(INMS, mute_idx), b"Mute"),
            unmute: non_empty(res.string_line(INMS, unmute_idx), b"Unmute"),
            buddy: non_empty(res.string_line(INMS, buddy_idx), b"Buddy"),
            not_buddy: non_empty(res.string_line(INMS, not_buddy_idx), b"Not Buddy"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RoomActionButtonIds {
    pub mute: i16,
    pub stats: i16,
    pub find: i16,
    pub buddy: i16,
    pub host_game: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoomCommand {
    Mute,
    Stats,
    Find,
    Buddy,
    HostGame,
    Join,
    Leave,
}

pub(crate) fn can_join_room_game(
    room: &MetaserverRoom,
    game_id: u32,
    allow_missing_plugins: bool,
) -> bool {
    room.game(game_id).is_some_and(|g| {
        let compat_ok = g.incompatible.is_none()
            || (allow_missing_plugins
                && matches!(g.incompatible, Some(GameIncompatibility::MissingPlugins(_))));
        compat_ok && !g.is_closed && (!g.in_progress || g.allows_midgame)
    })
}

pub(crate) fn apply_common_action_buttons(
    dialog: &mut Dialog,
    ids: RoomActionButtonIds,
    labels: &RoomActionLabels,
    room: &MetaserverRoom,
    sel_player: Option<u32>,
) {
    let is_other = sel_player.is_some_and(|id| id != 0 && id != room.user_id);

    dialog.set_enabled_if(ids.mute, is_other);
    let gagged = sel_player.is_some_and(|id| room.is_gagged(id));
    dialog.set_button_caption_if_changed(
        ids.mute,
        if gagged { &labels.unmute } else { &labels.mute },
    );

    let can_stats = sel_player.is_some() || (!room.is_guest && room.user_id != 0);
    dialog.set_enabled_if(ids.stats, can_stats);
    dialog.set_enabled_if(ids.find, room.connected);

    dialog.set_enabled_if(ids.buddy, is_other && !room.is_guest);
    let is_buddy = sel_player.is_some_and(|id| room.is_buddy(id));
    dialog.set_button_caption_if_changed(
        ids.buddy,
        if is_buddy {
            &labels.not_buddy
        } else {
            &labels.buddy
        },
    );

    dialog.set_enabled_if(
        ids.host_game,
        room.connected && room.pending_room_id.is_none(),
    );
}

pub(crate) fn send_room_chat(
    typed: Vec<u8>,
    active_tab: RoomTab,
    selected_player: Option<u32>,
    room: &MetaserverRoom,
    out: &mut Vec<MetaserverAction>,
) {
    if typed.is_empty() {
        return;
    }
    if typed.starts_with(b".") {
        out.push(MetaserverAction::SendChat(Text(typed)));
    } else if active_tab == RoomTab::Players
        && let Some(target_id) = selected_player.filter(|&id| id != 0 && id != room.user_id)
    {
        out.push(MetaserverAction::SendWhisper {
            target_id,
            text: Text(typed),
        });
    } else {
        out.push(MetaserverAction::SendChat(Text(typed)));
    }
}

pub(crate) fn buddy_or_order_double_click(
    pid: u32,
    results: &[SearchPlayerResult],
    room: &MetaserverRoom,
    out: &mut Vec<MetaserverAction>,
) {
    if let Some(entry) = results.iter().find(|r| r.player_id == pid) {
        if Some(entry.room_id) != room.active_room_id {
            out.push(MetaserverAction::GoToPlayer {
                player_id: entry.player_id,
                room_id: entry.room_id,
            });
        } else {
            out.push(MetaserverAction::OpenPlayerInfo(entry.player_id));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn dispatch_room_command(
    cmd: RoomCommand,
    room: &MetaserverRoom,
    selected_player: Option<u32>,
    selected_game: Option<u32>,
    host_game_name: &Text,
    host_port: u16,
    shift_held: bool,
    out: &mut Vec<MetaserverAction>,
) {
    match cmd {
        RoomCommand::Mute => {
            if let Some(pid) = selected_player.filter(|&id| id != 0 && id != room.user_id) {
                out.push(MetaserverAction::ToggleGag(pid));
            }
        }
        RoomCommand::Stats => {
            let target = selected_player
                .or_else(|| (!room.is_guest && room.user_id != 0).then_some(room.user_id));
            if let Some(pid) = target {
                out.push(MetaserverAction::OpenPlayerInfo(pid));
            }
        }
        RoomCommand::Find => {
            out.push(MetaserverAction::OpenFindPlayer);
        }
        RoomCommand::Buddy => {
            if let Some(pid) = selected_player.filter(|&id| id != 0 && id != room.user_id) {
                let action = if room.is_buddy(pid) {
                    MetaserverAction::RemoveBuddy(pid)
                } else {
                    MetaserverAction::AddBuddy(pid)
                };
                out.push(action);
            }
        }
        RoomCommand::HostGame => {
            let name = if host_game_name.0.is_empty() {
                b"Metaserver Game".to_vec()
            } else {
                host_game_name.0.clone()
            };
            out.push(MetaserverAction::HostGame {
                name: Text(name),
                password: Text::default(),
                port: host_port,
                autohost: shift_held,
            });
        }
        RoomCommand::Join => {
            if let Some(gid) = selected_game {
                out.push(MetaserverAction::JoinGame(gid));
            } else {
                out.push(MetaserverAction::JoinSelectedGame);
            }
        }
        RoomCommand::Leave => {
            out.push(MetaserverAction::Disconnect);
        }
    }
}

pub(crate) fn non_empty(bytes: &[u8], fallback: &[u8]) -> Vec<u8> {
    if bytes.is_empty() {
        fallback.to_vec()
    } else {
        bytes.to_vec()
    }
}

pub(crate) fn room_popup_entry(r: &RoomEntry, max_players: u16) -> RoomPopupEntry {
    RoomPopupEntry {
        room_id: r.info.room_id,
        name: r.name.0.clone(),
        player_count: r.info.player_count,
        max_players,
        game_count: r.info.game_count,
        room_type: r.info.room_type,
        room_flags: r.info.room_flags,
        is_full: r.is_full,
        is_locked: r.is_locked,
        available: true,
    }
}

pub(crate) fn player_row_of(p: &RoomPlayer) -> PlayerRow {
    PlayerRow {
        id: p.player_id as i32,
        icon: i16::from(p.icon_index),
        name: p.name.0.clone(),
        colors: split_colors(p.colors),
        ready: false,
        host: false,
        in_team: false,
        heading: false,
        right: Vec::new(),
        right_under_bar: false,
        rank_icon: (p.rank_icon >= 0).then_some(p.rank_icon as u16),
        is_buddy: p.is_buddy,
        is_gagged: p.is_gagged,
        is_admin_watermark: p.flags & PLAYER_FLAG_ADMIN != 0,
        dimmed: p.in_game,
    }
}

pub(crate) fn search_rows_of(
    entries: &[SearchPlayerResult],
    room: &MetaserverRoom,
) -> Vec<PlayerRow> {
    entries
        .iter()
        .map(|e| PlayerRow {
            id: e.player_id as i32,
            icon: 0,
            name: e.name.0.clone(),
            colors: split_colors(e.colors),
            ready: false,
            host: false,
            in_team: false,
            heading: false,
            right: e.room_name.0.clone(),
            right_under_bar: false,
            rank_icon: (e.rank_icon >= 0).then_some(e.rank_icon as u16),
            is_buddy: room.is_buddy(e.player_id),
            is_gagged: room.is_gagged(e.player_id),
            is_admin_watermark: e.flags & PLAYER_FLAG_ADMIN != 0,
            dimmed: e.in_game,
        })
        .collect()
}

pub(crate) fn game_row_of(g: &RoomGame, game_types: &[Vec<u8>]) -> GameRow {
    let scoring_name = game_types
        .get(usize::from(g.scoring))
        .cloned()
        .unwrap_or_default();
    let raw_version = g.description.parameters.version;
    let version_text = if raw_version == TFL_GAMEPLAY_VERSION
        || TFL_METASERVER_VERSION_RANGE.contains(&raw_version)
    {
        b"v1.5".to_vec()
    } else if raw_version == M3_GAMEPLAY_VERSION {
        b"v1.3.1".to_vec()
    } else {
        let gv = gameplay_version_from_version_id(
            raw_version as i32,
            g.description.parameters.build as i16,
        );
        let version = if gv > 0 {
            gameplay_version_to_string(gv)
        } else {
            String::new()
        };
        if version.is_empty() {
            Vec::new()
        } else {
            format!("v{version}").into_bytes()
        }
    };
    GameRow {
        game_id: g.game_id,
        name: until_nul(&g.description.game_name).to_vec(),
        map_name: until_nul(&g.description.map_name).to_vec(),
        scoring_type: g.scoring,
        scoring_name,
        player_count: g.description.player_count,
        max_players: g.description.parameters.max_players.max(1) as u8,
        has_password: g.has_password,
        in_progress: g.in_progress,
        allows_midgame: g.allows_midgame,
        is_closed: g.is_closed,
        seconds_remaining: g.seconds_remaining,
        time_limit_minutes: (g.description.parameters.time_limit / MINUTE_TICKS).max(0),
        version_text,
        incompatible_reason: g.incompatible.as_ref().map(|i| i.message().0),
        options_summary: Vec::new(),
    }
}

pub(crate) enum ChatSyncOp<'a> {
    Clear,
    Line(&'a RoomChatLine),
}

pub(crate) fn sync_chat_lines(
    chat_synced: &mut u64,
    chat_clear_rev: &mut u64,
    room: &MetaserverRoom,
    mut on_op: impl FnMut(ChatSyncOp<'_>),
) -> bool {
    let effective_seq = room.chat_seq.max(room.chat.len() as u64);
    let mut dirty = false;

    if room.chat_clear_rev != *chat_clear_rev || effective_seq < *chat_synced {
        on_op(ChatSyncOp::Clear);
        *chat_clear_rev = room.chat_clear_rev;
        *chat_synced = effective_seq.saturating_sub(room.chat.len() as u64);
        dirty = true;
    }

    if effective_seq > *chat_synced {
        let delta = (effective_seq - *chat_synced) as usize;
        let len = room.chat.len();
        if delta > len {
            if *chat_synced > 0 {
                on_op(ChatSyncOp::Clear);
            }
            for line in &room.chat {
                on_op(ChatSyncOp::Line(line));
            }
        } else {
            let start = len - delta;
            for line in room.chat.iter().skip(start) {
                on_op(ChatSyncOp::Line(line));
            }
        }
        *chat_synced = effective_seq;
        dirty = true;
    }

    dirty
}

pub(crate) fn append_chat_line(list: &mut List, line: &RoomChatLine) {
    let color = [line.color[0], line.color[1], line.color[2]];
    let kind = match line.kind {
        RoomChatKind::Chat => 0,
        RoomChatKind::WhisperFrom => 1,
        RoomChatKind::WhisperTo => 4,
        RoomChatKind::ServerNotice | RoomChatKind::Motd | RoomChatKind::LocalCommand => 2,
    };
    list.add_chat_of_kind(kind, &line.sender_name.0, color, &line.text.0);
}
