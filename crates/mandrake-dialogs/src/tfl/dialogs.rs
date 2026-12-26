use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_session::net::{DEFAULT_PORT, NetScreen};
use mandrake_session::tfl::TflGame;
use mandrake_session::{
    Action, Briefing, FrameInput, FrameOutput, MainMenu, MetaserverAction, MetaserverSettings,
    NewGame, Postgame, Screen, Session, SoundCue, Text, UiEvent,
};
use mandrake_tag::font::Bitmap32;
use mandrake_tag::tfl::menus::TFL_METASERVER_MUSIC;
use mandrake_tag::{Rect, TagArchive};

use super::tags::{METASERVER_ROOM_ART, tag_data};
use super::{BLACK, CANVAS, MAIN, NEGA, PRDI, endi, lobby, metaserver, net, notice};
use crate::MenuCanvas;
use crate::controls::list::list_flags;
use crate::controls::prol::PrologueGpuLayer;
use crate::core::{Dialog, DialogCanvasHost, DialogStack, Hit};
use crate::resources::Resources;
use crate::screens::briefing::{self, BriefingStyle};
use crate::screens::main_menu::{self, Background, Layout};
use crate::screens::metaserver::{MetaserverFrame, MetaserverFrameOutput};
use crate::screens::postgame;
use crate::screens::{OpenScreen, ScreenFrame};

const fn main_layout(background2: bool) -> Layout {
    Layout {
        dialog: MAIN,
        art: MAIN,
        flags: if background2 { 0x90 } else { 0x15 },
        background: if background2 {
            Background::Dialog(9)
        } else {
            Background::BitmapItem(8)
        },
        version: VERSION_TEXT,
    }
}

pub const VERSION_TEXT: &[u8] = b"|i1.5-mandrake|p";

const NEGA_OK: i16 = 1;
const NEGA_CANCEL: i16 = 2;
const NEGA_LEVELS: i16 = 3;
const NEGA_DIFFICULTIES: i16 = 4;

pub(super) const EDIT_RING: mandrake_tag::font::RgbColor = [0; 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    Main,
    NewGame,
    Films,
    Prologue,
    Epilogue,
    SavedGames,
    FilmReport,
    Restoring,
    Net,
    NetLobby,
    NetBarrier,
    NetEnd,
    NetNotice(notice::Kind),
}

const NARRATION_STYLE: BriefingStyle = BriefingStyle {
    caption_below_art: true,
};

pub struct MenuInput<'a> {
    pub events: &'a [UiEvent],
    pub now_ms: u64,
    pub shift: bool,
    pub ctrl: bool,
    pub g_held: bool,
    pub music_busy: bool,
}

#[derive(Debug, Default)]
pub struct MenuOutput {
    pub actions: Vec<Action>,
    pub metaserver_actions: Vec<MetaserverAction>,
    pub sounds: Vec<SoundCue>,
    pub clicked_urls: Vec<Text>,
}

pub struct TflDialogs {
    archive: Arc<TagArchive>,
    inrg_override: Option<Arc<[u8]>>,
    pub(super) res: Resources,
    stack: DialogStack,
    shown: Option<Shown>,
    metaserver: metaserver::TflMetaserverController,
    metaserver_settings: Option<MetaserverSettings>,
    metaserver_host_port: u16,
    metaserver_game_name: Text,
    host: DialogCanvasHost,
    prologue_scroll: Option<(Rect, f32, i32, bool)>,
    main: Option<Box<dyn OpenScreen>>,
    levels: Vec<FourCC>,
    narration: Option<(Box<dyn OpenScreen>, Briefing)>,
    epilogue: Option<Box<dyn OpenScreen>>,
    shared: Option<Box<dyn OpenScreen>>,
}

impl TflDialogs {
    pub fn new(archive: TagArchive) -> Self {
        Self::with_shared_archive(Arc::new(archive))
    }

    pub fn with_shared_archive(archive: Arc<TagArchive>) -> Self {
        let res = Self::resources_for(Arc::clone(&archive), None);
        Self {
            archive,
            inrg_override: None,
            res,
            stack: DialogStack::tfl(),
            shown: None,
            metaserver: metaserver::TflMetaserverController::new(),
            metaserver_settings: None,
            metaserver_host_port: DEFAULT_PORT,
            metaserver_game_name: Text::default(),
            host: DialogCanvasHost::new(CANVAS),
            prologue_scroll: None,
            main: None,
            levels: Vec::new(),
            narration: None,
            epilogue: None,
            shared: None,
        }
    }

    fn resources_for(archive: Arc<TagArchive>, inrg_override: Option<Arc<[u8]>>) -> Resources {
        let mut res = Resources::from_source(move |group, id| {
            if group == FourCC(*b".256")
                && id == METASERVER_ROOM_ART
                && let Some(bytes) = inrg_override.as_ref()
            {
                return Some(bytes.to_vec());
            }
            tag_data(&archive, &group.0, id)
        });
        res.set_edit_ring(EDIT_RING);
        res
    }

    pub(super) fn sync_archive(&mut self, archive: &Arc<TagArchive>) -> bool {
        if Arc::ptr_eq(&self.archive, archive) {
            return false;
        }
        self.archive = Arc::clone(archive);
        self.res = Self::resources_for(Arc::clone(&self.archive), self.inrg_override.clone());
        self.host.mark_dirty(true, true);
        true
    }

    pub fn set_metaserver_room_art(&mut self, inrg: Option<Vec<u8>>) {
        let next: Option<Arc<[u8]>> = inrg.map(Arc::from);
        if self.inrg_override.as_deref() == next.as_deref() {
            return;
        }
        self.inrg_override = next;
        self.res = Self::resources_for(Arc::clone(&self.archive), self.inrg_override.clone());
        self.host.mark_dirty(true, true);
    }

    pub fn set_metaserver_settings(&mut self, settings: Option<MetaserverSettings>) {
        self.metaserver_settings = settings;
    }

    pub fn set_metaserver_host_port(&mut self, port: u16) {
        self.metaserver_host_port = port;
    }

    pub fn set_metaserver_game_name(&mut self, name: Text) {
        self.metaserver_game_name = name;
    }

    pub fn top(&self) -> Option<&Dialog> {
        self.stack.top()
    }

    pub fn canvas(&self) -> &Bitmap32 {
        self.host.canvas_or_init(|| self.render_canvas())
    }

    pub fn menu_canvas(&mut self) -> MenuCanvas<'_> {
        self.host.compose_static(CANVAS, &self.stack);
        let prologue: Option<PrologueGpuLayer<'_>> = self
            .stack
            .iter()
            .find_map(|d| d.gpu_prologue())
            .map(|(_, p)| p);
        MenuCanvas {
            canvas: self.host.static_canvas(),
            revision: self.host.static_revision(),
            size: CANVAS,
            backdrop: None,
            prologue,
            scroll: self.prologue_scroll,
            fade_to_black: 0.0,
        }
    }

    pub fn stack(&self) -> &DialogStack {
        &self.stack
    }

    pub fn reset(&mut self) {
        self.stack.clear();
        self.shown = None;
        self.metaserver.clear();
        self.prologue_scroll = None;
        self.main = None;
        self.levels.clear();
        self.narration = None;
        self.epilogue = None;
        self.shared = None;
        self.host.reset();
    }

    pub fn frame(&mut self, session: &Session, input: &MenuInput<'_>) -> MenuOutput {
        let mut out = MenuOutput::default();
        let Some(tfl) = session.tfl() else {
            return out;
        };
        self.sync_archive(&tfl.archive);
        if let Some(ms) = session.metaserver_screen() {
            if self.shown.is_some()
                || self.main.is_some()
                || self.epilogue.is_some()
                || self.shared.is_some()
                || self.narration.is_some()
            {
                self.shown = None;
                self.main = None;
                self.epilogue = None;
                self.shared = None;
                self.narration = None;
            }
            let was_active = self.metaserver.is_active();
            let behind_layout = layout(tfl);
            let behind_menu = MainMenu {
                multiplayer: true,
                ..behind(tfl)
            };
            self.stack.place((CANVAS.0 as i32, CANVAS.1 as i32));
            if self.metaserver.ensure_open(
                &ms,
                Some((&behind_layout, &behind_menu)),
                &mut self.res,
                &mut self.stack,
            ) {
                self.host.mark_dirty(true, true);
                self.stack.place((CANVAS.0 as i32, CANVAS.1 as i32));
            }
            let mut hits = Vec::new();
            self.stack.set_shift_held(input.shift);
            for event in input.events {
                self.stack.event(event, &mut hits);
            }
            let (now_tick, ticks) = self.host.advance_tick(input.now_ms);
            self.stack.tick(ticks, now_tick, &mut hits);
            let frame_input = FrameInput {
                now_ms: input.now_ms,
                size: CANVAS,
                events: input.events,
                sound_busy: input.music_busy,
                shift_held: input.shift,
                ctrl_held: input.ctrl,
            };
            let mut ms_out = MetaserverFrameOutput::default();
            self.metaserver.frame(
                &ms,
                &mut MetaserverFrame {
                    stack: &mut self.stack,
                    res: &mut self.res,
                    input: &frame_input,
                    now_tick,
                    ticks,
                    hits: &hits,
                    host_port: self.metaserver_host_port,
                    host_game_name: &self.metaserver_game_name,
                    out: &mut ms_out,
                },
            );
            if !was_active || !input.music_busy {
                out.sounds.push(SoundCue::Music(TFL_METASERVER_MUSIC));
            }
            out.actions.extend(ms_out.actions);
            out.metaserver_actions.extend(ms_out.metaserver_actions);
            out.sounds.extend(ms_out.sounds);
            out.clicked_urls.extend(ms_out.clicked_urls);
            let (any_dirty, static_dirty) = self.stack.redraw_with_static(&self.res, now_tick);
            self.host.mark_dirty(any_dirty, static_dirty);
            self.prologue_scroll = DialogCanvasHost::prologue_scroll(&self.stack);
            return out;
        }
        if self.metaserver.is_active() {
            self.metaserver.clear();
            self.stack.clear();
            self.shown = None;
            self.host.mark_dirty(true, true);
            out.sounds.push(SoundCue::Stop);
        }
        let screen = session.screen();
        let want = match screen {
            Screen::MainMenu(_) => Shown::Main,
            Screen::NewGame(_) => Shown::NewGame,
            Screen::Films(_) => Shown::Films,
            Screen::Briefing(_) => Shown::Prologue,
            Screen::Postgame(_) => Shown::Epilogue,
            Screen::SavedGames(_) => Shown::SavedGames,
            Screen::Restoring(_) => Shown::Restoring,
            Screen::FilmReport(_) => Shown::FilmReport,
            Screen::Net(NetScreen::Lobby(_) | NetScreen::GameOptions(_)) => Shown::NetLobby,
            Screen::Net(NetScreen::Postgame(..)) => Shown::NetEnd,
            Screen::Net(NetScreen::EndBarrier { .. }) => Shown::NetBarrier,
            Screen::Net(n) if let Some(kind) = notice::kind(&n) => Shown::NetNotice(kind),
            Screen::Net(n) if net::is_tfl_screen(&n) => Shown::Net,
            _ => return out,
        };
        let session_settings = session.metaserver_settings();
        self.stack.set_shift_held(input.shift);
        self.stack.place((CANVAS.0 as i32, CANVAS.1 as i32));
        if self.shown != Some(want) {
            self.open(tfl, &screen, session_settings, &mut out);
            self.shown = Some(want);
            self.host.mark_dirty(true, true);
            self.stack.place((CANVAS.0 as i32, CANVAS.1 as i32));
        }
        let mut hits = Vec::new();
        for event in input.events {
            self.stack.event(event, &mut hits);
        }
        let (now_tick, ticks) = self.host.advance_tick(input.now_ms);
        self.stack.tick(ticks, now_tick, &mut hits);
        match want {
            Shown::Main => {
                self.main_frame(&screen, input, now_tick, ticks, &hits, &mut out);
            }
            Shown::NewGame => self.new_game_frame(&hits, &mut out),
            Shown::Prologue => {
                self.narration_frame(input, now_tick, ticks, &hits, &mut out);
            }
            Shown::Epilogue => {
                if let Screen::Postgame(page) = screen {
                    self.epilogue_frame(page, input, now_tick, ticks, &hits, &mut out);
                }
            }
            Shown::Films
            | Shown::SavedGames
            | Shown::Restoring
            | Shown::FilmReport
            | Shown::Net
            | Shown::NetLobby
            | Shown::NetBarrier
            | Shown::NetEnd
            | Shown::NetNotice(_) => {
                self.shared_frame(
                    &screen,
                    session_settings,
                    input,
                    now_tick,
                    ticks,
                    &hits,
                    &mut out,
                );
            }
        }
        let (any_dirty, static_dirty) = self.stack.redraw_with_static(&self.res, now_tick);
        self.host.mark_dirty(any_dirty, static_dirty);
        self.prologue_scroll = DialogCanvasHost::prologue_scroll(&self.stack);
        out
    }

    fn open(
        &mut self,
        tfl: &TflGame,
        screen: &Screen<'_>,
        session_settings: Option<&MetaserverSettings>,
        out: &mut MenuOutput,
    ) {
        self.stack.clear();
        self.main = None;
        self.epilogue = None;
        self.shared = None;
        match *screen {
            Screen::SavedGames(saves) => {
                let menu = MainMenu {
                    saved_games: true,
                    ..behind(tfl)
                };
                if let Some(d) = main_menu::dialog(&layout(tfl), &menu, &mut self.res) {
                    self.stack.push(d);
                }
                self.shared = crate::screens::saved_games::open_over_game(
                    saves,
                    &mut self.res,
                    &mut self.stack,
                );
            }
            Screen::Net(net @ (NetScreen::Lobby(_) | NetScreen::GameOptions(_))) => {
                self.shared = lobby::open(&net, &mut self.res, &mut self.stack);
            }
            Screen::Net(NetScreen::Postgame(..)) => {
                self.shared = endi::open(screen, &mut self.res, &mut self.stack);
            }
            Screen::Net(NetScreen::EndBarrier { .. }) => {
                self.shared = crate::screens::open(screen, &mut self.res, &mut self.stack);
            }
            Screen::Net(n) if notice::is_notice(&n) => {
                if !matches!(n, NetScreen::Notice(_)) {
                    self.shared = notice::open(&n, &mut self.res, &mut self.stack);
                } else {
                    let menu = MainMenu {
                        multiplayer: true,
                        ..behind(tfl)
                    };
                    if let Some(d) = main_menu::dialog(&layout(tfl), &menu, &mut self.res) {
                        self.stack.push(d);
                    }
                    self.shared = notice::open(&n, &mut self.res, &mut self.stack);
                }
            }
            Screen::Net(net) => {
                let menu = MainMenu {
                    multiplayer: true,
                    ..behind(tfl)
                };
                if let Some(d) = main_menu::dialog(&layout(tfl), &menu, &mut self.res) {
                    self.stack.push(d);
                }
                let settings = self.metaserver_settings.as_ref().or(session_settings);
                self.shared = net::open(&net, settings, &mut self.res, &mut self.stack);
            }
            Screen::Restoring(restoring) => {
                out.sounds.push(SoundCue::Stop);
                self.shared =
                    crate::screens::restoring::open(restoring, &mut self.res, &mut self.stack);
            }
            Screen::Postgame(page) => {
                out.sounds.push(SoundCue::Stop);
                self.epilogue = postgame::open(page, &mut self.res, &mut self.stack);
            }
            Screen::MainMenu(menu) => {
                self.main =
                    main_menu::open_with(&layout(tfl), menu, &mut self.res, &mut self.stack);
            }
            Screen::NewGame(new_game) => {
                if let Some(d) = main_menu::dialog(&layout(tfl), &behind(tfl), &mut self.res) {
                    self.stack.push(d);
                }
                if let Some(d) = self.new_game(new_game) {
                    self.stack.push(d);
                }
            }
            Screen::Films(films) => {
                out.sounds.push(SoundCue::Stop);
                self.shared = crate::screens::films::open(films, &mut self.res, &mut self.stack);
            }
            Screen::FilmReport(report) => {
                out.sounds.push(SoundCue::Stop);
                self.shared =
                    crate::screens::film_report::open(report, &mut self.res, &mut self.stack);
            }
            Screen::Briefing(narration) => {
                out.sounds.push(SoundCue::Stop);
                let data = Briefing {
                    narration: None,
                    ..narration.clone()
                };
                self.narration =
                    briefing::open_styled(&data, &mut self.res, &mut self.stack, NARRATION_STYLE)
                        .map(|open| (open, data));
                if self.stack.find_mut(PRDI).is_some()
                    && let Some(music) = narration.narration
                {
                    out.sounds.push(SoundCue::Narration(music));
                }
            }
            _ => {}
        }
    }

    fn main_frame(
        &mut self,
        screen: &Screen<'_>,
        input: &MenuInput<'_>,
        now_tick: u64,
        ticks: i32,
        hits: &[Hit],
        out: &mut MenuOutput,
    ) {
        let Some(open) = self.main.as_mut() else {
            return;
        };
        let frame_input = FrameInput {
            now_ms: input.now_ms,
            size: CANVAS,
            events: input.events,
            sound_busy: input.music_busy,
            shift_held: input.shift || input.g_held,
            ctrl_held: input.ctrl,
        };
        let mut done = FrameOutput::default();
        open.frame(
            screen,
            &mut ScreenFrame {
                stack: &mut self.stack,
                res: &mut self.res,
                input: &frame_input,
                now_tick,
                ticks,
                hits,
                out: &mut done,
            },
        );
        out.actions.extend(done.actions);
        out.sounds.extend(done.sounds);
    }

    #[allow(clippy::too_many_arguments)]
    fn shared_frame(
        &mut self,
        screen: &Screen<'_>,
        session_settings: Option<&MetaserverSettings>,
        input: &MenuInput<'_>,
        now_tick: u64,
        ticks: i32,
        hits: &[Hit],
        out: &mut MenuOutput,
    ) {
        let Some(open) = self.shared.as_mut() else {
            return;
        };
        let settings = self.metaserver_settings.as_ref().or(session_settings);
        open.sync_metaserver_settings(settings, &mut self.stack, &mut self.res);
        let frame_input = FrameInput {
            now_ms: input.now_ms,
            size: CANVAS,
            events: input.events,
            sound_busy: input.music_busy,
            shift_held: input.shift,
            ctrl_held: input.ctrl,
        };
        let mut done = FrameOutput::default();
        open.frame(
            screen,
            &mut ScreenFrame {
                stack: &mut self.stack,
                res: &mut self.res,
                input: &frame_input,
                now_tick,
                ticks,
                hits,
                out: &mut done,
            },
        );
        open.drain_metaserver_actions(&mut out.metaserver_actions);
        open.drain_clicked_urls(&mut out.clicked_urls);
        out.actions.extend(done.actions);
        out.sounds.extend(done.sounds);
    }

    fn new_game(&mut self, new_game: &NewGame) -> Option<Dialog> {
        let def = self.res.dialog(NEGA)?;
        let res = &mut self.res;
        let mut d = Dialog::new(&def, NEGA, 0x18, res);
        d.set_background(res.art(FourCC(*b"inng")), 0);
        d.set_list_unfocusable(NEGA_DIFFICULTIES);
        if let Some(list) = d.control_mut(NEGA_DIFFICULTIES).and_then(|c| c.list_mut()) {
            list.set_flag(list_flags::FOCUSABLE, false);
            list.set_flag(list_flags::FRAME, false);
            for (i, d) in new_game.difficulties.iter().enumerate() {
                list.add_row(&d.name.0, i as i32, true);
            }
            list.select_value(i32::from(new_game.difficulty));
        }
        if let Some(list) = d.control_mut(NEGA_LEVELS).and_then(|c| c.list_mut()) {
            list.set_double_click_item(NEGA_OK);
            list.set_flag(list_flags::FOCUS_RING, false);
            list.set_flag(list_flags::FRAME, false);
            let look = crate::controls::list::EntryLook {
                listed: true,
                order: 0,
            };
            for (i, level) in new_game.levels.iter().enumerate() {
                list.add_unmarked_entry(&level.name.0, i as i32, look);
            }
            if let Some(first) = new_game
                .levels
                .iter()
                .position(|l| Some(l.mesh) == new_game.level)
            {
                list.select(first);
            }
        }
        d.set_focus(NEGA_LEVELS);
        d.set_default_item(NEGA_OK);
        d.set_cancel_item(NEGA_CANCEL);
        self.levels = new_game.levels.iter().map(|l| l.mesh).collect();
        Some(d)
    }

    fn new_game_frame(&mut self, hits: &[Hit], out: &mut MenuOutput) {
        for hit in hits.iter().filter(|h| h.dialog == NEGA) {
            match hit.item {
                NEGA_OK => {
                    let Some(d) = self.stack.find_mut(NEGA) else {
                        continue;
                    };
                    let level = d
                        .control(NEGA_LEVELS)
                        .and_then(|c| c.list())
                        .and_then(|l| l.selected_value())
                        .and_then(|v| self.levels.get(v as usize).copied());
                    let difficulty = d
                        .control(NEGA_DIFFICULTIES)
                        .and_then(|c| c.list())
                        .and_then(|l| l.selected_value())
                        .unwrap_or(2) as i16;
                    match level {
                        Some(level) => out.actions.extend([
                            Action::ChooseLevel(level),
                            Action::ChooseDifficulty(difficulty),
                            Action::StartLevel,
                        ]),
                        None => out.actions.push(Action::Cancel),
                    }
                }
                NEGA_CANCEL => out.actions.push(Action::Cancel),
                _ => {}
            }
        }
    }

    fn narration_frame(
        &mut self,
        input: &MenuInput<'_>,
        now_tick: u64,
        ticks: i32,
        hits: &[Hit],
        out: &mut MenuOutput,
    ) {
        let Some((open, data)) = self.narration.as_mut() else {
            out.actions.push(Action::BriefingDone);
            return;
        };
        let frame_input = FrameInput {
            now_ms: input.now_ms,
            size: CANVAS,
            events: input.events,
            sound_busy: input.music_busy,
            shift_held: input.shift,
            ctrl_held: input.ctrl,
        };
        let mut done = FrameOutput::default();
        open.frame(
            &Screen::Briefing(data),
            &mut ScreenFrame {
                stack: &mut self.stack,
                res: &mut self.res,
                input: &frame_input,
                now_tick,
                ticks,
                hits,
                out: &mut done,
            },
        );
        out.sounds.extend(done.sounds);
        if done
            .actions
            .iter()
            .any(|a| matches!(a, mandrake_session::Action::BriefingDone))
        {
            self.narration = None;
            out.actions.push(Action::BriefingDone);
        }
    }

    fn epilogue_frame(
        &mut self,
        page: &Postgame,
        input: &MenuInput<'_>,
        now_tick: u64,
        ticks: i32,
        hits: &[Hit],
        out: &mut MenuOutput,
    ) {
        let Some(open) = self.epilogue.as_mut() else {
            return;
        };
        let frame_input = FrameInput {
            now_ms: input.now_ms,
            size: CANVAS,
            events: input.events,
            sound_busy: input.music_busy,
            shift_held: input.shift,
            ctrl_held: input.ctrl,
        };
        let mut done = FrameOutput::default();
        open.frame(
            &Screen::Postgame(page),
            &mut ScreenFrame {
                stack: &mut self.stack,
                res: &mut self.res,
                input: &frame_input,
                now_tick,
                ticks,
                hits,
                out: &mut done,
            },
        );
        for sound in done.sounds {
            if let SoundCue::Ambient(id) | SoundCue::Music(id) = sound {
                out.sounds.push(SoundCue::Music(id));
            }
        }
        for action in done.actions {
            match action {
                Action::NextLevel
                | Action::SkipLevel
                | Action::RestartLevel
                | Action::LastSavedGame
                | Action::QuitToMenu => {
                    self.epilogue = None;
                    out.actions.push(action);
                    break;
                }
                Action::SaveFilm | Action::SaveFilmAs(_) | Action::Cancel => {
                    out.actions.push(action);
                }
                _ => {}
            }
        }
    }

    fn render_canvas(&self) -> Bitmap32 {
        let mut bitmap = self.host.clone_or_compose_static(CANVAS, BLACK, |b| {
            for d in self.stack.iter() {
                crate::core::blit(b, d.bounds(), d.bitmap());
            }
        });
        let now_tick = self.host.now_tick();
        for d in self.stack.iter() {
            d.draw_prologues(&self.res, now_tick, &mut bitmap);
        }
        bitmap
    }
}

pub(crate) fn push_main_menu_behind(res: &mut Resources, stack: &mut DialogStack) -> Option<()> {
    let menu = MainMenu {
        new_game: true,
        tutorial: true,
        multiplayer: true,
        ..MainMenu::default()
    };
    stack.push(main_menu::dialog(&main_layout(false), &menu, res)?);
    Some(())
}

const fn layout(tfl: &TflGame) -> Layout {
    main_layout(tfl.prefs.menu_background2)
}

fn behind(tfl: &TflGame) -> MainMenu {
    MainMenu {
        new_game: true,
        tutorial: true,
        films: tfl.has_films(),
        intro: tfl.has_intro(),
        ..MainMenu::default()
    }
}
