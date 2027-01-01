use mandrake_common::FourCC;
use mandrake_session::MetaserverScreen;
use mandrake_session::metaserver::{
    FindPlayerModal, GamePasswordPrompt, MetaserverConnecting, MetaserverError, MetaserverRoom,
    MissingPluginsModal, PlayerInfoModal, ServerSelect, UrlPromptModal,
};

use super::{MetaserverFrame, MetaserverScreenKind};
use crate::core::DialogStack;
use crate::resources::Resources;

pub trait MetaserverUiStyle {
    type OpenContext<'a>;
    type ServerSelect;
    type Room;
    type Progress;
    type Password;
    type FindPlayer;
    type PlayerInfo;
    type UrlPrompt;
    type MissingPlugins;

    fn open_server_select(
        &mut self,
        _data: &ServerSelect,
        _ctx: &mut Self::OpenContext<'_>,
        _res: &mut Resources,
        _stack: &mut DialogStack,
    ) -> Option<Self::ServerSelect> {
        None
    }

    fn frame_server_select(
        _screen: &mut Self::ServerSelect,
        _data: &ServerSelect,
        _frame: &mut MetaserverFrame<'_>,
    ) {
    }

    fn open_room(
        &mut self,
        room: &MetaserverRoom,
        ctx: &mut Self::OpenContext<'_>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Room>;

    fn sync_room_background(
        screen: &mut Self::Room,
        room: &MetaserverRoom,
        stack: &mut DialogStack,
        now_tick: u64,
    );

    fn frame_room(screen: &mut Self::Room, room: &MetaserverRoom, frame: &mut MetaserverFrame<'_>);

    fn open_connecting(
        &mut self,
        data: &MetaserverConnecting,
        ctx: &mut Self::OpenContext<'_>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Progress>;

    fn open_error(
        &mut self,
        data: &MetaserverError,
        in_room: bool,
        ctx: &mut Self::OpenContext<'_>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Progress>;

    fn progress_dialog_id(screen: &Self::Progress) -> FourCC;

    fn frame_connecting(
        screen: &mut Self::Progress,
        data: &MetaserverConnecting,
        frame: &mut MetaserverFrame<'_>,
    );

    fn frame_error(
        screen: &mut Self::Progress,
        data: &MetaserverError,
        frame: &mut MetaserverFrame<'_>,
    );

    fn open_password(
        &mut self,
        data: &GamePasswordPrompt,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::Password>;

    fn password_dialog_id(screen: &Self::Password) -> FourCC;

    fn frame_password(
        screen: &mut Self::Password,
        data: &GamePasswordPrompt,
        frame: &mut MetaserverFrame<'_>,
    );

    fn open_find_player(
        &mut self,
        _data: &FindPlayerModal,
        _res: &mut Resources,
        _stack: &mut DialogStack,
    ) -> Option<Self::FindPlayer> {
        None
    }

    fn find_player_dialog_id(_screen: &Self::FindPlayer) -> FourCC {
        FourCC([0; 4])
    }

    fn frame_find_player(
        _screen: &mut Self::FindPlayer,
        _data: &FindPlayerModal,
        _frame: &mut MetaserverFrame<'_>,
    ) {
    }

    fn open_player_info(
        &mut self,
        _data: &PlayerInfoModal,
        _res: &mut Resources,
        _stack: &mut DialogStack,
    ) -> Option<Self::PlayerInfo> {
        None
    }

    fn player_info_dialog_id(_screen: &Self::PlayerInfo) -> FourCC {
        FourCC([0; 4])
    }

    fn frame_player_info(
        _screen: &mut Self::PlayerInfo,
        _data: &PlayerInfoModal,
        _frame: &mut MetaserverFrame<'_>,
    ) {
    }

    fn open_url_prompt(
        &mut self,
        data: &UrlPromptModal,
        in_room: bool,
        ctx: &mut Self::OpenContext<'_>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self::UrlPrompt>;

    fn url_prompt_dialog_id(screen: &Self::UrlPrompt) -> FourCC;

    fn frame_url_prompt(
        screen: &mut Self::UrlPrompt,
        data: &UrlPromptModal,
        frame: &mut MetaserverFrame<'_>,
    );

    fn open_missing_plugins(
        &mut self,
        _data: &MissingPluginsModal,
        _res: &mut Resources,
        _stack: &mut DialogStack,
    ) -> Option<Self::MissingPlugins> {
        None
    }

    fn missing_plugins_dialog_id(_screen: &Self::MissingPlugins) -> FourCC {
        FourCC([0; 4])
    }

    fn frame_missing_plugins(
        _screen: &mut Self::MissingPlugins,
        _data: &MissingPluginsModal,
        _frame: &mut MetaserverFrame<'_>,
    ) {
    }
}

enum ModalState<S: MetaserverUiStyle> {
    None,
    Error(S::Progress),
    Password(S::Password),
    FindPlayer(S::FindPlayer),
    PlayerInfo(S::PlayerInfo),
    UrlPrompt(S::UrlPrompt),
    MissingPlugins(S::MissingPlugins),
}

enum ActiveState<S: MetaserverUiStyle> {
    ServerSelect(S::ServerSelect),
    Connecting(S::Progress),
    Error(S::Progress),
    Room {
        base: Box<S::Room>,
        modal: ModalState<S>,
    },
    StandaloneUrlPrompt(S::UrlPrompt),
}

pub struct GenericMetaserverController<S: MetaserverUiStyle> {
    style: S,
    kind: Option<MetaserverScreenKind>,
    state: Option<ActiveState<S>>,
}

impl<S: MetaserverUiStyle> GenericMetaserverController<S> {
    pub const fn with_style(style: S) -> Self {
        Self {
            style,
            kind: None,
            state: None,
        }
    }

    pub const fn style(&self) -> &S {
        &self.style
    }

    pub const fn style_mut(&mut self) -> &mut S {
        &mut self.style
    }

    pub fn clear(&mut self) {
        self.kind = None;
        self.state = None;
    }

    pub const fn is_active(&self) -> bool {
        self.kind.is_some()
    }

    pub fn ensure_open_with(
        &mut self,
        screen: &MetaserverScreen<'_>,
        mut ctx: S::OpenContext<'_>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> bool {
        let next = MetaserverScreenKind::of(screen);
        let want_room = next.uses_room_base()
            || matches!(
                screen,
                MetaserverScreen::Error(Some(_), _) | MetaserverScreen::UrlPrompt(Some(_), _)
            );
        let has_room = matches!(self.state, Some(ActiveState::Room { .. }));
        if self.kind == Some(next) && self.state.is_some() && want_room == has_room {
            return false;
        }

        if has_room && want_room {
            if let Some(ActiveState::Room { modal, .. }) = &mut self.state {
                pop_modal::<S>(modal, stack);
                *modal = open_room_modal(&mut self.style, screen, &mut ctx, res, stack);
            }
            self.kind = Some(next);
            return true;
        }

        stack.clear();
        self.state = match screen {
            MetaserverScreen::ServerSelect(s) => self
                .style
                .open_server_select(s, &mut ctx, res, stack)
                .map(ActiveState::ServerSelect),
            MetaserverScreen::Connecting(c) => self
                .style
                .open_connecting(c, &mut ctx, res, stack)
                .map(ActiveState::Connecting),
            MetaserverScreen::Error(None, e) => self
                .style
                .open_error(e, false, &mut ctx, res, stack)
                .map(ActiveState::Error),
            MetaserverScreen::UrlPrompt(None, u) => self
                .style
                .open_url_prompt(u, false, &mut ctx, res, stack)
                .map(ActiveState::StandaloneUrlPrompt),
            MetaserverScreen::Room(r)
            | MetaserverScreen::Error(Some(r), _)
            | MetaserverScreen::PasswordPrompt(r, _)
            | MetaserverScreen::FindPlayer(r, _)
            | MetaserverScreen::PlayerInfo(r, _)
            | MetaserverScreen::UrlPrompt(Some(r), _)
            | MetaserverScreen::MissingPlugins(r, _) => {
                self.style.open_room(r, &mut ctx, res, stack).map(|base| {
                    let modal = open_room_modal(&mut self.style, screen, &mut ctx, res, stack);
                    ActiveState::Room {
                        base: Box::new(base),
                        modal,
                    }
                })
            }
        };
        self.kind = Some(next);
        true
    }

    pub fn frame(&mut self, screen: &MetaserverScreen<'_>, frame: &mut MetaserverFrame<'_>) {
        let Some(state) = &mut self.state else {
            return;
        };
        match (state, screen) {
            (ActiveState::ServerSelect(s), MetaserverScreen::ServerSelect(data)) => {
                S::frame_server_select(s, data, frame);
            }
            (ActiveState::Connecting(c), MetaserverScreen::Connecting(data)) => {
                S::frame_connecting(c, data, frame);
            }
            (ActiveState::Error(e), MetaserverScreen::Error(_, data)) => {
                S::frame_error(e, data, frame);
            }
            (
                ActiveState::Room {
                    base,
                    modal: ModalState::None,
                },
                MetaserverScreen::Room(r)
                | MetaserverScreen::FindPlayer(r, _)
                | MetaserverScreen::PlayerInfo(r, _)
                | MetaserverScreen::MissingPlugins(r, _),
            ) => {
                S::frame_room(base, r, frame);
            }
            (
                ActiveState::Room {
                    base,
                    modal: ModalState::Error(e),
                },
                MetaserverScreen::Error(Some(r), data),
            ) => {
                S::sync_room_background(base, r, frame.stack, frame.now_tick);
                S::frame_error(e, data, frame);
            }
            (
                ActiveState::Room {
                    base,
                    modal: ModalState::Password(p),
                },
                MetaserverScreen::PasswordPrompt(r, data),
            ) => {
                S::sync_room_background(base, r, frame.stack, frame.now_tick);
                S::frame_password(p, data, frame);
            }
            (
                ActiveState::Room {
                    base,
                    modal: ModalState::FindPlayer(f),
                },
                MetaserverScreen::FindPlayer(r, data),
            ) => {
                S::sync_room_background(base, r, frame.stack, frame.now_tick);
                S::frame_find_player(f, data, frame);
            }
            (
                ActiveState::Room {
                    base,
                    modal: ModalState::PlayerInfo(info),
                },
                MetaserverScreen::PlayerInfo(r, data),
            ) => {
                S::sync_room_background(base, r, frame.stack, frame.now_tick);
                S::frame_player_info(info, data, frame);
            }
            (
                ActiveState::Room {
                    base,
                    modal: ModalState::UrlPrompt(u),
                },
                MetaserverScreen::UrlPrompt(Some(r), data),
            ) => {
                S::sync_room_background(base, r, frame.stack, frame.now_tick);
                S::frame_url_prompt(u, data, frame);
            }
            (
                ActiveState::Room {
                    base,
                    modal: ModalState::MissingPlugins(m),
                },
                MetaserverScreen::MissingPlugins(r, data),
            ) => {
                S::sync_room_background(base, r, frame.stack, frame.now_tick);
                S::frame_missing_plugins(m, data, frame);
            }
            (ActiveState::StandaloneUrlPrompt(u), MetaserverScreen::UrlPrompt(_, data)) => {
                S::frame_url_prompt(u, data, frame);
            }
            _ => {}
        }
    }
}

impl<S: MetaserverUiStyle + Default> Default for GenericMetaserverController<S> {
    fn default() -> Self {
        Self::with_style(S::default())
    }
}

impl<S> GenericMetaserverController<S>
where
    S: for<'a> MetaserverUiStyle<OpenContext<'a> = ()>,
{
    pub fn ensure_open(
        &mut self,
        screen: &MetaserverScreen<'_>,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> bool {
        self.ensure_open_with(screen, (), res, stack)
    }
}

fn open_room_modal<S: MetaserverUiStyle>(
    style: &mut S,
    screen: &MetaserverScreen<'_>,
    ctx: &mut S::OpenContext<'_>,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> ModalState<S> {
    match screen {
        MetaserverScreen::Room(_) => ModalState::None,
        MetaserverScreen::Error(_, e) => style
            .open_error(e, true, ctx, res, stack)
            .map_or(ModalState::None, ModalState::Error),
        MetaserverScreen::PasswordPrompt(_, p) => style
            .open_password(p, res, stack)
            .map_or(ModalState::None, ModalState::Password),
        MetaserverScreen::FindPlayer(_, f) => style
            .open_find_player(f, res, stack)
            .map_or(ModalState::None, ModalState::FindPlayer),
        MetaserverScreen::PlayerInfo(_, info) => style
            .open_player_info(info, res, stack)
            .map_or(ModalState::None, ModalState::PlayerInfo),
        MetaserverScreen::UrlPrompt(_, u) => style
            .open_url_prompt(u, true, ctx, res, stack)
            .map_or(ModalState::None, ModalState::UrlPrompt),
        MetaserverScreen::MissingPlugins(_, m) => style
            .open_missing_plugins(m, res, stack)
            .map_or(ModalState::None, ModalState::MissingPlugins),
        _ => ModalState::None,
    }
}

fn pop_modal<S: MetaserverUiStyle>(modal: &mut ModalState<S>, stack: &mut DialogStack) {
    let expected = match modal {
        ModalState::None => return,
        ModalState::Error(e) => S::progress_dialog_id(e),
        ModalState::Password(p) => S::password_dialog_id(p),
        ModalState::FindPlayer(f) => S::find_player_dialog_id(f),
        ModalState::PlayerInfo(i) => S::player_info_dialog_id(i),
        ModalState::UrlPrompt(u) => S::url_prompt_dialog_id(u),
        ModalState::MissingPlugins(m) => S::missing_plugins_dialog_id(m),
    };
    if stack.top().is_some_and(|d| d.id == expected) {
        stack.pop();
    }
    *modal = ModalState::None;
}
