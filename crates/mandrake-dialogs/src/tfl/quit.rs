use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_session::{Action, FrameInput, FrameOutput, Screen, Session, UiEvent};
use mandrake_tag::font::Bitmap32;
use mandrake_tag::{Rect, TagArchive};

use super::CANVAS;
use super::dialogs::EDIT_RING;
use super::tags::tag_data;
use crate::core::{DialogStack, TICKS_PER_SECOND};
use crate::resources::Resources;
use crate::screens::{OpenScreen, ScreenFrame};

pub const QUDI: FourCC = FourCC(*b"qudi");

pub struct TflQuitDialog {
    res: Resources,
    stack: DialogStack,
    canvas: Bitmap32,
    revision: u64,
    tick: Option<u64>,
    shift_held: bool,
    open: Option<(crate::screens::ScreenKind, Box<dyn OpenScreen>)>,
}

impl TflQuitDialog {
    pub fn open(archive: TagArchive) -> Option<Self> {
        Self::open_shared(Arc::new(archive))
    }

    pub fn open_shared(archive: Arc<TagArchive>) -> Option<Self> {
        let mut res = Resources::from_source(move |group, id| tag_data(&archive, &group.0, id));
        res.set_edit_ring(EDIT_RING);
        res.dialog(QUDI)?;
        Some(Self {
            res,
            stack: DialogStack::tfl(),
            canvas: Bitmap32::new(CANVAS.0 as i32, CANVAS.1 as i32, 0),
            revision: 1,
            tick: None,
            shift_held: false,
            open: None,
        })
    }

    pub fn set_shift_held(&mut self, shift: bool) {
        self.shift_held = shift;
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn modeless_rect(&self) -> Option<[i32; 4]> {
        use crate::screens::ScreenKind;
        let top = self.stack.top()?;
        (self.open.as_ref().map(|(k, _)| *k) == Some(ScreenKind::UnitTrading)
            && top.id == crate::screens::unit_trading::UNTR)
            .then(|| {
                let b = top.bounds();
                [b.left, b.top, b.width(), b.height()]
            })
    }

    pub fn stack(&self) -> &DialogStack {
        &self.stack
    }

    pub fn frame(&mut self, session: &Session, events: &[UiEvent], now_ms: u64) -> Vec<Action> {
        self.frame_screen(&session.screen(), events, now_ms)
    }

    pub fn frame_screen(
        &mut self,
        screen: &Screen<'_>,
        events: &[UiEvent],
        now_ms: u64,
    ) -> Vec<Action> {
        self.frame_screen_with_shift(screen, events, now_ms, self.shift_held)
    }

    pub fn frame_screen_with_shift(
        &mut self,
        screen: &Screen<'_>,
        events: &[UiEvent],
        now_ms: u64,
        shift_held: bool,
    ) -> Vec<Action> {
        use crate::screens::ScreenKind;
        self.shift_held = shift_held;
        let kind = ScreenKind::of(screen);
        let wanted = kind.over_the_game() && kind != ScreenKind::Playing;
        let mut opened = false;
        if self.open.as_ref().map(|(k, _)| *k) != Some(kind) {
            self.stack.clear();
            self.open = None;
            if wanted {
                self.open = crate::screens::open(screen, &mut self.res, &mut self.stack)
                    .map(|open| (kind, open));
                self.stack.place((CANVAS.0 as i32, CANVAS.1 as i32));
                opened = self.open.is_some();
            }
            if !opened {
                self.compose();
                self.revision += 1;
            }
        }
        let Some((_, open)) = self.open.as_mut() else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        self.stack.set_shift_held(shift_held);
        for event in events {
            self.stack.event(event, &mut hits);
        }
        let now_tick = now_ms * TICKS_PER_SECOND / 1000;
        let ticks = now_tick.saturating_sub(self.tick.unwrap_or(now_tick)) as i32;
        self.tick = Some(now_tick);
        self.stack.tick(ticks, now_tick, &mut hits);
        let input = FrameInput {
            now_ms,
            size: CANVAS,
            events,
            sound_busy: false,
            shift_held,
            ctrl_held: false,
        };
        let mut out = FrameOutput::default();
        open.frame(
            screen,
            &mut ScreenFrame {
                stack: &mut self.stack,
                res: &mut self.res,
                input: &input,
                now_tick,
                ticks,
                hits: &hits,
                out: &mut out,
            },
        );
        self.stack.place((CANVAS.0 as i32, CANVAS.1 as i32));
        if self.stack.redraw(&self.res, now_tick) || opened || self.revision == 1 {
            self.compose();
            self.revision += 1;
        }
        out.actions
    }

    pub fn canvas(&self) -> &Bitmap32 {
        &self.canvas
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn bounds(&self) -> Rect {
        self.stack
            .iter()
            .map(|d| d.bounds())
            .reduce(|a, b| {
                Rect::new(
                    a.top.min(b.top),
                    a.left.min(b.left),
                    a.bottom.max(b.bottom),
                    a.right.max(b.right),
                )
            })
            .unwrap_or(Rect::new(0, 0, 0, 0))
    }

    fn compose(&mut self) {
        self.canvas.pixels.fill(0);
        for d in self.stack.iter() {
            crate::core::blit(&mut self.canvas, d.bounds(), d.bitmap());
        }
    }
}
