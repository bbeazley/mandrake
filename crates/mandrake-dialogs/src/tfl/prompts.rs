use mandrake_common::FourCC;
use mandrake_session::UiEvent;
use mandrake_tag::font::Bitmap32;
use mandrake_tag::{Rect, TagArchive};

use super::dialogs::EDIT_RING;
use super::tags::tag_data;
use super::{BLACK, CANVAS};
use crate::MenuCanvas;
use crate::core::{Dialog, DialogStack, TICKS_PER_SECOND};
use crate::resources::Resources;

const SPRITE_CACHE_PROMPT_ID: FourCC = FourCC(*b"spcp");
const PROMPT_BUILD: i16 = 1;
const PROMPT_SKIP: i16 = 2;
const PROMPT_TITLE: i16 = 3;
const PROMPT_BODY: i16 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpriteCachePromptChoice {
    BuildCache,
    Skip,
}

pub struct TflSpriteCachePrompt {
    res: Resources,
    stack: DialogStack,
    canvas: Bitmap32,
    revision: u64,
    composed: Option<u64>,
    tick: Option<u64>,
}

impl TflSpriteCachePrompt {
    pub fn new(archive: std::sync::Arc<TagArchive>, is_integrated_or_cpu: bool) -> Option<Self> {
        let mut res = Resources::from_source(move |group, id| tag_data(&archive, &group.0, id));
        res.set_edit_ring(EDIT_RING);
        res.art(FourCC(*b"baie"))?;
        let def = mandrake_tag::dialog::DialogDefinition {
            version: 0,
            rect: Rect::new(0, 0, 212, 440),
            items: Vec::new(),
        };
        let mut dialog = Dialog::new(
            &def,
            SPRITE_CACHE_PROMPT_ID,
            crate::core::dialog_flags::CENTERED | crate::core::dialog_flags::MODAL,
            &mut res,
        );

        let body: &[u8] = if is_integrated_or_cpu {
            b"Mandrake can build a one-time sprite interpolation cache to smooth Myth: The Fallen Lords unit animations.\r\r|bIntegrated or software graphics detected:|p building the cache uses the GPU and may take several minutes.\r\rYou can change this setting anytime in the launcher (Sprite Interpolation)."
        } else {
            b"Mandrake can build a one-time sprite interpolation cache to smooth Myth: The Fallen Lords unit animations.\r\rThis uses your GPU: it is fast on a discrete GPU, or may take several minutes on integrated graphics.\r\rYou can change this setting anytime in the launcher (Sprite Interpolation)."
        };

        let stat = FourCC(*b"stat");
        let butt = FourCC(*b"butt");
        dialog.add_control(
            stat,
            PROMPT_TITLE,
            Rect::new(18, 22, 38, 418),
            b"|bSprite Interpolation Cache|p",
            &mut res,
        );
        dialog.add_control(
            stat,
            PROMPT_BODY,
            Rect::new(44, 22, 166, 418),
            body,
            &mut res,
        );
        dialog.add_control(
            butt,
            PROMPT_SKIP,
            Rect::new(172, 200, 194, 292),
            b"Skip",
            &mut res,
        );
        dialog.add_control(
            butt,
            PROMPT_BUILD,
            Rect::new(172, 304, 194, 418),
            b"Build Cache",
            &mut res,
        );
        dialog.set_default_item(PROMPT_BUILD);
        dialog.set_cancel_item(PROMPT_SKIP);

        let mut stack = DialogStack::tfl();
        stack.place((CANVAS.0 as i32, CANVAS.1 as i32));
        stack.push(dialog);
        stack.redraw(&res, 0);
        Some(Self {
            res,
            stack,
            canvas: Bitmap32::new(CANVAS.0 as i32, CANVAS.1 as i32, BLACK),
            revision: 1,
            composed: None,
            tick: None,
        })
    }

    pub fn handle_events(
        &mut self,
        events: &[UiEvent],
        now_ms: u64,
    ) -> Option<SpriteCachePromptChoice> {
        let mut hits = Vec::new();
        for event in events {
            self.stack.event(event, &mut hits);
        }
        let now_tick = now_ms * TICKS_PER_SECOND / 1000;
        let ticks = now_tick.saturating_sub(self.tick.unwrap_or(now_tick)) as i32;
        self.tick = Some(now_tick);
        self.stack.tick(ticks, now_tick, &mut hits);
        if self.stack.redraw(&self.res, now_tick) {
            self.revision = self.revision.wrapping_add(1);
        }
        for hit in hits {
            if hit.dialog == SPRITE_CACHE_PROMPT_ID {
                if hit.item == PROMPT_BUILD {
                    return Some(SpriteCachePromptChoice::BuildCache);
                }
                if hit.item == PROMPT_SKIP {
                    return Some(SpriteCachePromptChoice::Skip);
                }
            }
        }
        None
    }

    pub fn menu_canvas(&mut self) -> MenuCanvas<'_> {
        if self.composed != Some(self.revision) {
            let now_tick = self.tick.unwrap_or(0);
            self.stack.redraw(&self.res, now_tick);
            self.canvas.pixels.fill(BLACK);
            for d in self.stack.iter() {
                crate::core::blit(&mut self.canvas, d.bounds(), d.bitmap());
            }
            self.composed = Some(self.revision);
        }
        MenuCanvas {
            canvas: &self.canvas,
            revision: self.revision,
            size: CANVAS,
            backdrop: None,
            prologue: None,
            scroll: None,
            fade_to_black: 0.0,
        }
    }
}

pub struct TflProgressScreen {
    res: Resources,
    stack: DialogStack,
    canvas: Bitmap32,
    revision: u64,
    composed: Option<u64>,
    tick: Option<u64>,
    last_text: String,
    last_fraction: i16,
}

impl TflProgressScreen {
    pub fn new(archive: std::sync::Arc<TagArchive>) -> Option<Self> {
        let mut res = Resources::from_source(move |group, id| tag_data(&archive, &group.0, id));
        res.set_edit_ring(EDIT_RING);
        let def = res.dialog(crate::screens::restoring::PRDB)?;
        let mut dialog = Dialog::new(&def, crate::screens::restoring::PRDB, 0x58, &mut res);
        dialog.set_background(res.art(FourCC(*b"inbp")), 0);
        dialog.set_visible(crate::screens::restoring::CANCEL, true);
        dialog.set_cancel_item(crate::screens::restoring::CANCEL);
        if let Some((item, bar)) = dialog
            .control_mut(crate::screens::restoring::BAR)
            .and_then(|c| c.progress_mut())
        {
            bar.set_color(item, crate::controls::progress::TFL_COLOR);
            bar.set_fraction(item, 0);
        }
        let mut stack = DialogStack::tfl();
        stack.place((CANVAS.0 as i32, CANVAS.1 as i32));
        stack.push(dialog);
        Some(Self {
            res,
            stack,
            canvas: Bitmap32::new(CANVAS.0 as i32, CANVAS.1 as i32, BLACK),
            revision: 1,
            composed: None,
            tick: None,
            last_text: String::new(),
            last_fraction: -1,
        })
    }

    pub fn handle_events(&mut self, events: &[UiEvent], now_ms: u64) -> bool {
        let mut hits = Vec::new();
        for event in events {
            self.stack.event(event, &mut hits);
        }
        let now_tick = now_ms * TICKS_PER_SECOND / 1000;
        let ticks = now_tick.saturating_sub(self.tick.unwrap_or(now_tick)) as i32;
        self.tick = Some(now_tick);
        self.stack.tick(ticks, now_tick, &mut hits);
        if self.stack.redraw(&self.res, now_tick) {
            self.revision = self.revision.wrapping_add(1);
        }
        hits.iter().any(|h| {
            h.dialog == crate::screens::restoring::PRDB
                && h.item == crate::screens::restoring::CANCEL
        })
    }

    pub fn update(&mut self, text: &str, fraction: i16) {
        let frac = fraction.clamp(0, 256);
        if self.last_text == text && self.last_fraction == frac {
            return;
        }
        if let Some(dialog) = self.stack.find_mut(crate::screens::restoring::PRDB) {
            if self.last_text != text {
                dialog.set_static_text(crate::screens::restoring::TEXT, text.as_bytes());
                self.last_text = text.to_string();
            }
            if self.last_fraction != frac {
                if let Some((item, bar)) = dialog
                    .control_mut(crate::screens::restoring::BAR)
                    .and_then(|c| c.progress_mut())
                {
                    bar.set_fraction(item, frac);
                }
                self.last_fraction = frac;
            }
        }
        self.stack.redraw(&self.res, self.tick.unwrap_or(0));
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn menu_canvas(&mut self) -> MenuCanvas<'_> {
        if self.composed != Some(self.revision) {
            self.stack.redraw(&self.res, self.tick.unwrap_or(0));
            self.canvas.pixels.fill(BLACK);
            for d in self.stack.iter() {
                crate::core::blit(&mut self.canvas, d.bounds(), d.bitmap());
            }
            self.composed = Some(self.revision);
        }
        MenuCanvas {
            canvas: &self.canvas,
            revision: self.revision,
            size: CANVAS,
            backdrop: None,
            prologue: None,
            scroll: None,
            fade_to_black: 0.0,
        }
    }
}
