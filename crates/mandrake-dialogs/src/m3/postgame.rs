use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_session::{Action, FilmPages, Narration, Postgame, PostgameReport, Screen, SoundCue};
use mandrake_view::interface_bitmap::InterfaceArt;

use super::modals::{SaveFilmModal, follow_save_film};
use super::{
    CANVAS, DIBA, TEXT_COLOR, advance_prologue_scroll, is_skip_event, open_panel,
    set_jpeg_background, style_button,
};
use crate::controls::button::button_flags;
use crate::controls::carnage::{CarnageText, Page};
use crate::controls::list::list_flags;
use crate::core::{Dialog, DialogStack, dialog_flags};
use crate::resources::Resources;
use crate::screens::{OpenScreen, ScreenFrame};

pub const INSU: FourCC = FourCC(*b"insu");
pub const INGE: FourCC = FourCC(*b"inge");
pub const POCR: FourCC = FourCC(*b"pocr");

const BUTTON_ART: FourCC = FourCC(*b"SFB1");
const POCR_BG_ART: FourCC = FourCC(*b"infs");
const POCR_TAB_ART: FourCC = FourCC(*b"JTab");
const POCR_TAB_SEQUENCE: i32 = 3;
const EPILOGUE_JPEG: FourCC = FourCC(*b"epil");
const REPORT_WHITE: [u16; 3] = [0xffff; 3];
const REPORT_BASE_WIDTH: i32 = 330;
const REPORT_SCALE_X: f32 = CANVAS.0 as f32 / 640.0;
const REPORT_SCALE_Y: f32 = CANVAS.1 as f32 / 480.0;

pub const QUIT: i16 = 1;
pub const SAVE_FILM: i16 = 2;
pub const REVERT: i16 = 3;
pub const RESTART: i16 = 4;
pub const NEXT_LEVEL: i16 = 5;
pub const REPORT_ITEM: i16 = 1099;
pub const PROLOGUE_ITEM: i16 = 2222;

pub const POCR_OK: i16 = 1;
pub const POCR_STATS: i16 = 2;
pub const POCR_GRAPH: i16 = 3;
pub const POCR_HEADER: i16 = 4;
pub const POCR_FIRST_TAB: i16 = 5;
pub const POCR_LAST_TAB: i16 = 11;

pub const INGE_PROLOGUE: i16 = 1;
const DEFAULT_SCROLL_STEP_TICKS: i32 = 3;
const TICKS_PER_SECOND: f32 = 30.0;
const PROLOGUE_STEP_PX: f32 = CANVAS.1 as f32 / 768.0;
const SOUND_FADE_TICKS: u16 = 15;

fn narration_text_for(data: &Postgame, res: &Resources) -> Option<Vec<u8>> {
    let text_id = data.narration_text.or_else(|| {
        let audio = data.ambient?;
        let bytes = audio.0;
        match &bytes[2..4] {
            b"ss" => Some(FourCC([bytes[0], bytes[1], b's', b'v'])),
            b"ff" => Some(FourCC([bytes[0], bytes[1], b'f', b'a'])),
            _ => None,
        }
    })?;
    let mut raw = res.tag(FourCC(*b"text"), text_id)?;
    while raw.last() == Some(&0) {
        raw.pop();
    }
    Some(raw)
}

pub fn open(
    data: &Postgame,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let mut dialog = open_panel(INSU, None, 0, res)?;
    if let Some(art_id) = data.art
        && !set_jpeg_background(&mut dialog, art_id, res)
        && let Some(art) = res.art(art_id)
    {
        dialog.set_background(Some(art), i32::from(data.art_sequence));
    }

    for id in [QUIT, SAVE_FILM, REVERT, RESTART, NEXT_LEVEL] {
        style_button(&mut dialog, id, BUTTON_ART, 3, res);
    }

    let exits = &data.exits;
    dialog.set_visible(QUIT, exits.quit);
    dialog.set_visible(SAVE_FILM, true);
    dialog.set_enabled(SAVE_FILM, exits.save_film);
    dialog.set_visible(REVERT, exits.last_saved);
    dialog.set_visible(RESTART, exits.restart);
    dialog.set_visible(NEXT_LEVEL, exits.next);

    let default = if exits.next {
        NEXT_LEVEL
    } else if exits.last_saved {
        REVERT
    } else if exits.restart {
        RESTART
    } else {
        QUIT
    };
    dialog.set_default_item(default);
    dialog.set_cancel_item(if exits.quit { QUIT } else { default });

    let heading_font = res
        .m3_font(4)
        .or_else(|| res.m3_font(3))
        .or_else(|| res.font(3))
        .cloned();
    let table_font = res
        .m3_font(2)
        .or_else(|| res.m3_font(3))
        .or_else(|| res.font(0))
        .cloned();
    if let Some((item, report)) = dialog.control_mut(REPORT_ITEM).and_then(|c| c.report_mut()) {
        report.set_fonts(item, heading_font, table_font);
        report.set_scale(item, REPORT_SCALE_X, REPORT_SCALE_Y, REPORT_BASE_WIDTH);
        report.set_page(item, data.report.epilogue.as_ref());
        report.set_colors(item, [REPORT_WHITE; 3]);
    }

    let has_prologue = if let Some(text) = narration_text_for(data, res) {
        let family = res
            .m3_font(5)
            .or_else(|| res.m3_font(2))
            .or_else(|| res.font(0))
            .cloned();
        if let (Some(family), Some((item, prol))) = (
            family,
            dialog
                .control_mut(PROLOGUE_ITEM)
                .and_then(|c| c.prologue_mut()),
        ) {
            prol.set_data(item, TEXT_COLOR, &family, &text, res);
            true
        } else {
            false
        }
    } else {
        false
    };

    let scroll_step_ticks = if data.narration_scroll_step_ticks > 0 {
        i32::from(data.narration_scroll_step_ticks)
    } else {
        DEFAULT_SCROLL_STEP_TICKS
    };

    stack.push(dialog);
    Some(Box::new(PostgameScreen {
        narration_started: false,
        has_prologue,
        scroll_step_ticks,
        clock_ms: None,
        credit: 0,
        save_modal: None,
    }))
}

struct PostgameScreen {
    narration_started: bool,
    has_prologue: bool,
    scroll_step_ticks: i32,
    clock_ms: Option<u64>,
    credit: i32,
    save_modal: Option<SaveFilmModal>,
}

impl OpenScreen for PostgameScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Postgame(data) = screen else {
            return;
        };

        if !self.narration_started {
            self.narration_started = true;
            self.clock_ms = Some(frame.input.now_ms);
            if let Some(ambient) = data.ambient {
                frame.out.sounds.push(SoundCue::Narration(ambient));
            }
        }

        if follow_save_film(
            &mut self.save_modal,
            data.save_film.as_ref(),
            frame.res,
            frame.stack,
            frame.hits,
            &mut frame.out.actions,
        ) {
            return;
        }

        if let Some(dialog) = frame.stack.find_mut(INSU) {
            dialog.set_enabled_if(SAVE_FILM, data.exits.save_film);
            if self.has_prologue {
                let elapsed_ms = frame
                    .input
                    .now_ms
                    .saturating_sub(self.clock_ms.unwrap_or(frame.input.now_ms));
                let px_per_sec =
                    (TICKS_PER_SECOND / self.scroll_step_ticks as f32) * PROLOGUE_STEP_PX;
                advance_prologue_scroll(
                    dialog,
                    PROLOGUE_ITEM,
                    &mut self.credit,
                    frame.ticks,
                    self.scroll_step_ticks,
                    elapsed_ms,
                    px_per_sec,
                );
            }
        }

        for hit in frame.hits.iter().filter(|h| h.dialog == INSU) {
            let (action, stops_narration) = match hit.item {
                QUIT => (Some(Action::QuitToMenu), true),
                SAVE_FILM => (Some(Action::SaveFilm), false),
                REVERT => (Some(Action::LastSavedGame), true),
                RESTART => (Some(Action::RestartLevel), true),
                NEXT_LEVEL => (Some(Action::NextLevel), true),
                _ => (None, false),
            };
            if stops_narration {
                frame.out.sounds.push(SoundCue::Stop);
            }
            if let Some(action) = action {
                frame.out.actions.push(action);
            }
        }
    }
}

pub fn open_campaign_end(
    data: &Narration,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let art_id = data.art.unwrap_or(EPILOGUE_JPEG);
    if let Some(mut diba) = open_panel(DIBA, None, 0, res) {
        if !set_jpeg_background(&mut diba, art_id, res)
            && let Some(art) = res.art(art_id)
        {
            diba.set_background(Some(art), 0);
        }
        stack.push(diba);
    }

    if let Some(mut inge) = open_panel(
        INGE,
        None,
        dialog_flags::CENTERED | dialog_flags::TRANSPARENT,
        res,
    ) {
        let family = res.m3_font(3).or_else(|| res.font(4)).cloned();
        if let (Some(family), Some((item, prol))) = (
            family,
            inge.control_mut(INGE_PROLOGUE)
                .and_then(|c| c.prologue_mut()),
        ) {
            prol.set_data(item, TEXT_COLOR, &family, &data.text.0, res);
        }
        stack.push(inge);
    }

    Some(Box::new(CampaignEndScreen {
        narration: data.narration,
        started: false,
        clock_ms: None,
        credit: 0,
        over: false,
        done_sent: false,
    }))
}

struct CampaignEndScreen {
    narration: Option<FourCC>,
    started: bool,
    clock_ms: Option<u64>,
    credit: i32,
    over: bool,
    done_sent: bool,
}

impl OpenScreen for CampaignEndScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        if !matches!(screen, Screen::CampaignEnd(_)) {
            return;
        }
        let now_ms = frame.input.now_ms;
        let sound_busy = frame.input.sound_busy;
        let double_click = frame.stack.take_double_click();

        if !self.started {
            self.started = true;
            self.clock_ms = Some(now_ms);
            if let Some(narration) = self.narration {
                frame.out.sounds.push(SoundCue::Narration(narration));
            }
        }

        if frame.input.events.iter().any(is_skip_event) || double_click {
            self.over = true;
        } else if let Some(dialog) = frame.stack.find_mut(INGE) {
            let elapsed_ms = now_ms.saturating_sub(self.clock_ms.unwrap_or(now_ms));
            let px_per_sec =
                (TICKS_PER_SECOND / DEFAULT_SCROLL_STEP_TICKS as f32) * PROLOGUE_STEP_PX;
            let done = advance_prologue_scroll(
                dialog,
                INGE_PROLOGUE,
                &mut self.credit,
                frame.ticks,
                DEFAULT_SCROLL_STEP_TICKS,
                elapsed_ms,
                px_per_sec,
            );
            if done && !sound_busy {
                self.over = true;
            }
        }

        if self.over && !self.done_sent {
            self.done_sent = true;
            frame.out.sounds.push(SoundCue::FadeOut {
                ticks: SOUND_FADE_TICKS,
            });
            frame.out.actions.push(Action::NarrationDone);
        }
    }
}

const fn pocr_page_of(tab: i16) -> Page {
    match tab - POCR_FIRST_TAB {
        0 => Page::Stats(0),
        1 => Page::Stats(1),
        t => Page::Graph(t - 2),
    }
}

fn pocr_page_valid(pages: &FilmPages, page: Page) -> bool {
    match page {
        Page::Stats(0) => true,
        Page::Stats(_) => pages.perm.is_some(),
        Page::Graph(g) => usize::try_from(g)
            .ok()
            .and_then(|g| pages.graphs.get(g))
            .is_some_and(Option::is_some),
    }
}

pub fn open_film_report(
    data: &PostgameReport,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let Some(def) = res.dialog(POCR) else {
        return Some(Box::new(NoFilmReportDialog { answered: false }));
    };
    let mut dialog = Dialog::new(&def, POCR, dialog_flags::MODAL, res);
    dialog.set_default_item(POCR_OK);
    dialog.set_cancel_item(POCR_OK);
    if let Some(art) = res.art(POCR_BG_ART) {
        dialog.set_background(Some(art), 0);
    }

    let tab_art = res.art(POCR_TAB_ART);
    let m3_font = res.m3_font(2).or_else(|| res.font(0)).cloned();
    let tab_uses_views = tab_art
        .as_ref()
        .is_some_and(|art| art.views(POCR_TAB_SEQUENCE) > 1);
    let tab_active_seq = if !tab_uses_views
        && tab_art.as_ref().is_some_and(|art| {
            art.coll
                .sequence((POCR_TAB_SEQUENCE + 1) as usize)
                .is_some()
        }) {
        POCR_TAB_SEQUENCE + 1
    } else {
        POCR_TAB_SEQUENCE
    };

    if let Some((item, button)) = dialog.control_mut(POCR_OK).and_then(|c| c.button_mut()) {
        button.set_flags(button_flags::TOP_LEFT | button_flags::NO_SHADOW);
        button.set_shape(item, tab_art.clone(), POCR_TAB_SEQUENCE);
        button.set_text_color(item, TEXT_COLOR);
        button.set_font(item, m3_font.clone());
    }

    if let Some(list) = dialog.list_mut(POCR_STATS) {
        list.set_flag(list_flags::FRAME, true);
        list.set_flag(list_flags::NO_ROW_CLICKS, true);
        list.set_font(m3_font.clone());
    }

    let text = CarnageText::new_m3(res);
    if let Some((item, header)) = dialog
        .control_mut(POCR_HEADER)
        .and_then(|c| c.carnage_header_mut())
    {
        header.set_text(item, text.clone());
    }

    let pages = data.pages.clone().unwrap_or_default();
    for tab in POCR_FIRST_TAB..=POCR_LAST_TAB {
        if let Some((item, button)) = dialog.control_mut(tab).and_then(|c| c.button_mut()) {
            button
                .set_flags(button_flags::TOP_LEFT | button_flags::NO_SHADOW | button_flags::STICKS);
            button.set_shape(item, tab_art.clone(), POCR_TAB_SEQUENCE);
            button.set_text_color(item, TEXT_COLOR);
            button.set_font(item, m3_font.clone());
        }
        dialog.set_enabled(tab, pocr_page_valid(&pages, pocr_page_of(tab)));
    }

    let mut screen = FilmReportScreen {
        text,
        pages,
        tab_art,
        tab_uses_views,
        tab_active_seq,
    };
    screen.show(&mut dialog, POCR_FIRST_TAB);
    stack.push(dialog);
    Some(Box::new(screen))
}

struct FilmReportScreen {
    text: CarnageText,
    pages: FilmPages,
    tab_art: Option<Arc<InterfaceArt>>,
    tab_uses_views: bool,
    tab_active_seq: i32,
}

impl FilmReportScreen {
    fn show(&mut self, dialog: &mut Dialog, tab: i16) {
        let page = pocr_page_of(tab);
        if pocr_page_valid(&self.pages, page) {
            match page {
                Page::Stats(n) => {
                    dialog.set_visible(POCR_STATS, true);
                    dialog.set_visible(POCR_GRAPH, false);
                    let rows = dialog
                        .control(POCR_STATS)
                        .map(|c| self.text.stats_rows(&self.pages, n, c.item.rect));
                    if let (Some(rows), Some(control)) =
                        (rows.clone(), dialog.control_mut(POCR_STATS))
                    {
                        control.item.dirty = true;
                        if let Some(list) = control.list_mut() {
                            list.set_carnage_rows(rows);
                        }
                    }
                    if let Some((item, header)) = dialog
                        .control_mut(POCR_HEADER)
                        .and_then(|c| c.carnage_header_mut())
                    {
                        header.set_page(item, page, rows.as_ref());
                    }
                }
                Page::Graph(g) => {
                    dialog.set_visible(POCR_STATS, false);
                    dialog.set_visible(POCR_GRAPH, true);
                    let shown = self.pages.graphs.get(g as usize).cloned().flatten();
                    if let Some((item, graph)) = dialog
                        .control_mut(POCR_GRAPH)
                        .and_then(|c| c.carnage_graph_mut())
                    {
                        graph.set_graph(item, g, shown);
                    }
                    if let Some((item, header)) = dialog
                        .control_mut(POCR_HEADER)
                        .and_then(|c| c.carnage_header_mut())
                    {
                        header.set_page(item, page, None);
                    }
                }
            }
        }
        for t in POCR_FIRST_TAB..=POCR_LAST_TAB {
            let selected = t == tab;
            if let Some((item, button)) = dialog.control_mut(t).and_then(|c| c.button_mut()) {
                if self.tab_uses_views {
                    button.set_state(item, i32::from(selected));
                } else {
                    let seq = if selected {
                        self.tab_active_seq
                    } else {
                        POCR_TAB_SEQUENCE
                    };
                    button.set_shape(item, self.tab_art.clone(), seq);
                    button.set_state(item, 0);
                }
            }
        }
    }
}

impl OpenScreen for FilmReportScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::FilmReport(_) = screen else {
            return;
        };
        let Some(dialog) = frame.stack.find_mut(POCR) else {
            return;
        };
        for hit in frame.hits.iter().filter(|h| h.dialog == POCR) {
            match hit.item {
                POCR_OK => frame.out.actions.push(Action::CloseReport),
                tab if (POCR_FIRST_TAB..=POCR_LAST_TAB).contains(&tab) => {
                    self.show(dialog, tab);
                }
                _ => {}
            }
        }
    }
}

struct NoFilmReportDialog {
    answered: bool,
}

impl OpenScreen for NoFilmReportDialog {
    fn frame(&mut self, _screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        if !std::mem::replace(&mut self.answered, true) {
            frame.out.actions.push(Action::CloseReport);
        }
    }
}
