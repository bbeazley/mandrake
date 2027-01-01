use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_session::metaserver::{
    GamePasswordPrompt, MetaserverConnecting, MetaserverError, MetaserverRoom, MetaserverScreen,
    UrlPromptModal,
};
use mandrake_session::{MainMenu, MetaserverAction, Text};
use mandrake_view::interface_bitmap::InterfaceArt;

use crate::controls::edit::edit_flags;
use crate::controls::game_list::GameRow;
use crate::controls::item_flags;
use crate::controls::lobby_rows::PlayerRow;
use crate::controls::room_popup::RoomPopupEntry;
use crate::core::{Dialog, DialogStack, dialog_flags};
use crate::resources::Resources;
use crate::screens::main_menu::{self, Layout};
use crate::screens::metaserver::room::{
    ChatSyncOp, append_chat_line, game_row_of, non_empty, player_row_of, room_popup_entry,
    sync_chat_lines,
};
use crate::screens::metaserver::{
    GenericMetaserverController, INMS, MEDI, MetaserverFrame, MetaserverUiStyle, NEGI, NEPI,
    password, progress, url_prompt,
};

const MEGR: FourCC = FourCC(*b"megr");
const INMB: FourCC = FourCC(*b"inmb");
const INNN: FourCC = FourCC(*b"innn");

pub const BANNER: i16 = 1;
pub const ROOM_POPUP: i16 = 2;
pub const PLAYERS: i16 = 3;
pub const GAMES: i16 = 4;
pub const CHAT: i16 = 5;
pub const LEAVE: i16 = 6;
pub const NEW_GAME: i16 = 7;
pub const JOIN: i16 = 8;
pub const CHAT_EDIT: i16 = 9;
pub const SEND: i16 = 10;
pub const MUTE: i16 = 11;

const STRING_MUTE: usize = 9;
const STRING_UNMUTE: usize = 10;

pub struct TflRoomScreen {
    nepi: Option<Arc<InterfaceArt>>,
    negi: Option<Arc<InterfaceArt>>,
    game_types: Vec<Vec<u8>>,
    rooms: Vec<RoomPopupEntry>,
    rooms_rev: Option<u64>,
    active_room_id: Option<i16>,
    max_players_per_room: u16,
    players: Vec<PlayerRow>,
    players_rev: Option<u64>,
    games: Vec<GameRow>,
    games_rev: Option<u64>,
    chat_synced: u64,
    chat_clear_rev: u64,
    last_selected_player: Option<u32>,
    last_selected_game: Option<u32>,
    mute_label: Vec<u8>,
    unmute_label: Vec<u8>,
}

impl TflRoomScreen {
    pub fn open(
        room: &MetaserverRoom,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self> {
        let def = res.dialog(MEDI)?;
        let mut dialog = Dialog::new(&def, MEDI, dialog_flags::MODAL, res);
        dialog.set_background(res.art(MEGR), 0);

        let inmb = res.art(INMB);
        if let Some((item, banner)) = dialog.control_mut(BANNER).and_then(|c| c.banner_mut()) {
            banner.set_art(item, inmb, 0, 0);
            banner.set_animated(item, false);
        }

        if let Some((item, edit)) = dialog.control_mut(CHAT_EDIT).and_then(|c| c.edit_mut()) {
            edit.set_flag(item, edit_flags::NO_BOX, true);
            edit.set_flag(item, edit_flags::FOCUS_RING, false);
            edit.set_flag(item, edit_flags::NO_WIDTH_LIMIT, true);
        }
        dialog.set_focus(CHAT_EDIT);

        if let Some(c) = dialog.control_mut(SEND) {
            c.item.flags |= item_flags::REPORT_AT_PRESS;
        }
        dialog.set_default_item(SEND);
        dialog.set_cancel_item(LEAVE);
        dialog.set_keyboard_equivalent(NEW_GAME, 'N', true);
        dialog.set_keyboard_equivalent(JOIN, 'J', true);

        if let Some(list) = dialog.list_mut(GAMES) {
            list.set_double_click_item(JOIN);
        }

        let mute_label = non_empty(res.string_line(INMS, STRING_MUTE), b"Mute");
        let unmute_label = non_empty(res.string_line(INMS, STRING_UNMUTE), b"Unmute");

        let mut screen = Self {
            nepi: res.art(NEPI),
            negi: res.art(NEGI),
            game_types: res.string_list(INNN).to_vec(),
            rooms: Vec::new(),
            rooms_rev: None,
            active_room_id: None,
            max_players_per_room: 0,
            players: Vec::new(),
            players_rev: None,
            games: Vec::new(),
            games_rev: None,
            chat_synced: 0,
            chat_clear_rev: room.chat_clear_rev,
            last_selected_player: room.selected_player,
            last_selected_game: room.selected_game,
            mute_label,
            unmute_label,
        };
        screen.sync(room, &mut dialog, 0);
        stack.push(dialog);
        Some(screen)
    }

    pub fn sync_background(
        &mut self,
        room: &MetaserverRoom,
        stack: &mut DialogStack,
        now_tick: u64,
    ) {
        if let Some(dialog) = stack.find_mut(MEDI) {
            self.sync(room, dialog, now_tick);
        }
    }

    fn sync(&mut self, room: &MetaserverRoom, dialog: &mut Dialog, now_tick: u64) {
        let display_room_id = room.display_room_id();
        if self.rooms_rev != Some(room.rooms_rev)
            || display_room_id != self.active_room_id
            || room.max_players_per_room != self.max_players_per_room
        {
            let room_entries: Vec<RoomPopupEntry> = room
                .rooms
                .iter()
                .map(|r| room_popup_entry(r, room.max_players_per_room))
                .collect();
            if let Some((item, popup)) = dialog
                .control_mut(ROOM_POPUP)
                .and_then(|c| c.room_popup_mut())
            {
                popup.set_rooms(item, room_entries.clone(), display_room_id);
            }
            self.rooms = room_entries;
            self.active_room_id = display_room_id;
            self.max_players_per_room = room.max_players_per_room;
            self.rooms_rev = Some(room.rooms_rev);
        }

        if self.players_rev != Some(room.players_rev) {
            let player_rows: Vec<PlayerRow> = room.players.iter().map(player_row_of).collect();
            if player_rows != self.players {
                if let Some(list) = dialog.list_mut(PLAYERS) {
                    list.set_player_rows(player_rows.clone(), self.nepi.clone());
                    if let Some(sel) = room.selected_player {
                        list.select_value(sel as i32);
                    }
                }
                if let Some(c) = dialog.control_mut(PLAYERS) {
                    c.item.dirty = true;
                }
                self.players = player_rows;
            }
            self.players_rev = Some(room.players_rev);
        }

        if self.games_rev != Some(room.games_rev) {
            let game_rows: Vec<GameRow> = room
                .games
                .iter()
                .map(|g| game_row_of(g, &self.game_types))
                .collect();
            if game_rows != self.games {
                if let Some(list) = dialog.list_mut(GAMES) {
                    list.set_game_rows(game_rows.clone(), self.negi.clone(), now_tick);
                    if let Some(sel) = room.selected_game {
                        list.select_value(sel as i32);
                    }
                }
                if let Some(c) = dialog.control_mut(GAMES) {
                    c.item.dirty = true;
                }
                self.games = game_rows;
            }
            self.games_rev = Some(room.games_rev);
        }

        let chat_dirty = sync_chat_lines(
            &mut self.chat_synced,
            &mut self.chat_clear_rev,
            room,
            |op| {
                if let Some(list) = dialog.list_mut(CHAT) {
                    match op {
                        ChatSyncOp::Clear => list.clear(),
                        ChatSyncOp::Line(line) => append_chat_line(list, line),
                    }
                }
            },
        );
        if chat_dirty && let Some(c) = dialog.control_mut(CHAT) {
            c.item.dirty = true;
        }

        self.update_action_buttons(room, dialog);
    }

    fn selected_player_id(dialog: &Dialog) -> Option<u32> {
        dialog.selected_list_value(PLAYERS).map(|v| v as u32)
    }

    fn update_action_buttons(&self, room: &MetaserverRoom, dialog: &mut Dialog) {
        let sel_player = Self::selected_player_id(dialog);
        let is_other = sel_player.is_some_and(|id| id != 0 && id != room.user_id);

        dialog.set_enabled_if(MUTE, is_other);
        let gagged = sel_player.is_some_and(|id| room.is_gagged(id));
        dialog.set_button_caption_if_changed(
            MUTE,
            if gagged {
                &self.unmute_label
            } else {
                &self.mute_label
            },
        );

        let sel_game = dialog
            .control(GAMES)
            .and_then(|c| c.list())
            .and_then(|l| l.selected_game_id());
        let can_join = sel_game.and_then(|id| room.game(id)).is_some_and(|g| {
            g.incompatible.is_none() && !g.is_closed && (!g.in_progress || g.allows_midgame)
        });
        dialog.set_enabled_if(JOIN, can_join);
        dialog.set_enabled_if(NEW_GAME, room.connected && room.pending_room_id.is_none());
    }

    pub fn frame(&mut self, room: &MetaserverRoom, frame: &mut MetaserverFrame<'_>) {
        let Some(dialog) = frame.stack.find_mut(MEDI) else {
            return;
        };
        self.sync(room, dialog, frame.now_tick);

        let sel_player = Self::selected_player_id(dialog);
        if sel_player != self.last_selected_player {
            self.last_selected_player = sel_player;
            frame
                .out
                .metaserver_actions
                .push(MetaserverAction::SelectPlayer(sel_player));
        }

        let sel_game = dialog
            .control(GAMES)
            .and_then(|c| c.list())
            .and_then(|l| l.selected_game_id());
        if sel_game != self.last_selected_game {
            self.last_selected_game = sel_game;
            frame
                .out
                .metaserver_actions
                .push(MetaserverAction::SelectGame(sel_game));
        }

        let hits: Vec<i16> = frame
            .hits
            .iter()
            .filter(|h| h.dialog == MEDI)
            .map(|h| h.item)
            .collect();
        for item in hits {
            match item {
                ROOM_POPUP => {
                    if let Some(target) = dialog
                        .control(ROOM_POPUP)
                        .and_then(|c| c.room_popup())
                        .and_then(|p| p.selected_room_id())
                        && Some(target) != room.display_room_id()
                    {
                        frame
                            .out
                            .metaserver_actions
                            .push(MetaserverAction::SwitchRoom(target));
                    }
                }
                SEND => {
                    let typed = dialog.edit_text_slice(CHAT_EDIT).to_vec();
                    if !typed.is_empty() {
                        dialog.set_edit_text(CHAT_EDIT, b"");
                        if typed.starts_with(b".") {
                            frame
                                .out
                                .metaserver_actions
                                .push(MetaserverAction::SendChat(Text(typed)));
                        } else if let Some(target_id) =
                            sel_player.filter(|&id| id != 0 && id != room.user_id)
                        {
                            frame
                                .out
                                .metaserver_actions
                                .push(MetaserverAction::SendWhisper {
                                    target_id,
                                    text: Text(typed),
                                });
                        } else {
                            frame
                                .out
                                .metaserver_actions
                                .push(MetaserverAction::SendChat(Text(typed)));
                        }
                    }
                }
                NEW_GAME => {
                    let name = if frame.host_game_name.0.is_empty() {
                        b"Metaserver Game".to_vec()
                    } else {
                        frame.host_game_name.0.clone()
                    };
                    frame
                        .out
                        .metaserver_actions
                        .push(MetaserverAction::HostGame {
                            name: Text(name),
                            password: Text::default(),
                            port: frame.host_port,
                            autohost: frame.input.shift_held,
                        });
                }
                JOIN => {
                    if let Some(gid) = sel_game {
                        frame
                            .out
                            .metaserver_actions
                            .push(MetaserverAction::JoinGame(gid));
                    } else {
                        frame
                            .out
                            .metaserver_actions
                            .push(MetaserverAction::JoinSelectedGame);
                    }
                }
                LEAVE => {
                    frame
                        .out
                        .metaserver_actions
                        .push(MetaserverAction::Disconnect);
                }
                MUTE => {
                    if let Some(pid) = sel_player.filter(|&id| id != 0 && id != room.user_id) {
                        frame
                            .out
                            .metaserver_actions
                            .push(MetaserverAction::ToggleGag(pid));
                    }
                }
                _ => {}
            }
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct TflMetaserverStyle;

fn push_behind(
    behind_menu: Option<(&Layout, &MainMenu)>,
    res: &mut Resources,
    stack: &mut DialogStack,
) {
    if let Some((layout, menu)) = behind_menu
        && let Some(d) = main_menu::dialog(layout, menu, res)
    {
        stack.push(d);
    }
}

impl MetaserverUiStyle for TflMetaserverStyle {
    type OpenContext<'a> = Option<(&'a Layout, &'a MainMenu)>;
    type ServerSelect = ();
    type Room = TflRoomScreen;
    type Progress = progress::ProgressScreen;
    type Password = password::PasswordPromptScreen;
    type FindPlayer = ();
    type PlayerInfo = ();
    type UrlPrompt = url_prompt::UrlPromptScreen;
    type MissingPlugins = ();

    fn open_room(
        &mut self,
        room: &MetaserverRoom,
        _ctx: &mut Self::OpenContext<'_>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Room> {
        TflRoomScreen::open(room, res, stack)
    }

    fn sync_room_background(
        screen: &mut Self::Room,
        room: &MetaserverRoom,
        stack: &mut DialogStack,
        now_tick: u64,
    ) {
        screen.sync_background(room, stack, now_tick);
    }

    fn frame_room(screen: &mut Self::Room, room: &MetaserverRoom, frame: &mut MetaserverFrame<'_>) {
        screen.frame(room, frame);
    }

    fn open_connecting(
        &mut self,
        data: &MetaserverConnecting,
        ctx: &mut Self::OpenContext<'_>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Progress> {
        push_behind(*ctx, res, stack);
        progress::ProgressScreen::open_connecting(data, res, stack)
    }

    fn open_error(
        &mut self,
        data: &MetaserverError,
        in_room: bool,
        ctx: &mut Self::OpenContext<'_>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Progress> {
        if !in_room {
            push_behind(*ctx, res, stack);
        }
        progress::ProgressScreen::open_error(data, res, stack)
    }

    fn progress_dialog_id(_screen: &Self::Progress) -> FourCC {
        progress::PRDN
    }

    fn frame_connecting(
        screen: &mut Self::Progress,
        data: &MetaserverConnecting,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame_connecting(data, frame);
    }

    fn frame_error(
        screen: &mut Self::Progress,
        data: &MetaserverError,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame_error(data, frame);
    }

    fn open_password(
        &mut self,
        data: &GamePasswordPrompt,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Password> {
        password::PasswordPromptScreen::open(data, res, stack)
    }

    fn password_dialog_id(_screen: &Self::Password) -> FourCC {
        password::GAPD
    }

    fn frame_password(
        screen: &mut Self::Password,
        data: &GamePasswordPrompt,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame(data, frame);
    }

    fn open_url_prompt(
        &mut self,
        data: &UrlPromptModal,
        in_room: bool,
        ctx: &mut Self::OpenContext<'_>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::UrlPrompt> {
        if !in_room {
            push_behind(*ctx, res, stack);
        }
        url_prompt::UrlPromptScreen::open(data, res, stack)
    }

    fn url_prompt_dialog_id(_screen: &Self::UrlPrompt) -> FourCC {
        url_prompt::MEUD
    }

    fn frame_url_prompt(
        screen: &mut Self::UrlPrompt,
        data: &UrlPromptModal,
        frame: &mut MetaserverFrame<'_>,
    ) {
        screen.frame(data, frame);
    }
}

pub type TflMetaserverController = GenericMetaserverController<TflMetaserverStyle>;

impl TflMetaserverController {
    pub const fn new() -> Self {
        Self::with_style(TflMetaserverStyle)
    }

    pub fn ensure_open(
        &mut self,
        screen: &MetaserverScreen<'_>,
        behind_menu: Option<(&Layout, &MainMenu)>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> bool {
        self.ensure_open_with(screen, behind_menu, res, stack)
    }
}
