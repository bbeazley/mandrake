use std::cell::OnceCell;

use mandrake_tag::Rect;
use mandrake_tag::font::Bitmap32;

use super::blit::{BlitBlend, blit, blit_blended};
use super::stack::DialogStack;
use super::{CANVAS_BLACK, TICKS_PER_SECOND};

pub(crate) struct DialogCanvasHost {
    canvas_size: (u32, u32),
    canvas: OnceCell<Bitmap32>,
    static_canvas: Bitmap32,
    window: (u32, u32),
    tick: Option<u64>,
    revision: u64,
    static_revision: u64,
    static_composed: Option<(u64, (u32, u32))>,
}

impl DialogCanvasHost {
    pub(crate) fn new(canvas_size: (u32, u32)) -> Self {
        Self {
            canvas_size,
            canvas: OnceCell::new(),
            static_canvas: Bitmap32::new(canvas_size.0 as i32, canvas_size.1 as i32, CANVAS_BLACK),
            window: canvas_size,
            tick: None,
            revision: 0,
            static_revision: 0,
            static_composed: None,
        }
    }

    pub(crate) fn canvas_size(&self) -> (u32, u32) {
        self.canvas_size
    }

    pub(crate) fn window(&self) -> (u32, u32) {
        self.window
    }

    pub(crate) fn set_window(&mut self, size: (u32, u32)) {
        self.window = size;
    }

    pub(crate) fn set_window_invalidating(&mut self, size: (u32, u32)) {
        if self.window != size {
            self.window = size;
            self.canvas.take();
        }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn static_revision(&self) -> u64 {
        self.static_revision
    }

    pub(crate) fn static_canvas(&self) -> &Bitmap32 {
        &self.static_canvas
    }

    pub(crate) fn now_tick(&self) -> u64 {
        self.tick.unwrap_or(0)
    }

    pub(crate) fn advance_tick(&mut self, now_ms: u64) -> (u64, i32) {
        let now_tick = now_ms * TICKS_PER_SECOND / 1000;
        let ticks = now_tick.saturating_sub(self.tick.unwrap_or(now_tick)) as i32;
        self.tick = Some(now_tick);
        (now_tick, ticks)
    }

    pub(crate) fn mark_dirty(&mut self, any_dirty: bool, static_dirty: bool) {
        if any_dirty {
            self.revision += 1;
            self.canvas.take();
        }
        if static_dirty {
            self.static_revision = self.revision;
        }
    }

    pub(crate) fn invalidate_canvas(&mut self) {
        self.canvas.take();
    }

    pub(crate) fn reset(&mut self) {
        self.tick = None;
        self.revision += 1;
        self.static_revision = self.revision;
        self.canvas.take();
        self.static_composed = None;
    }

    pub(crate) fn canvas_or_init(&self, render: impl FnOnce() -> Bitmap32) -> &Bitmap32 {
        self.canvas.get_or_init(render)
    }

    #[cfg(test)]
    pub(crate) fn has_cached_canvas(&self) -> bool {
        self.canvas.get().is_some()
    }

    pub(crate) fn compose_static_with(
        &mut self,
        size: (u32, u32),
        clear: u32,
        draw: impl FnOnce(&mut Bitmap32),
    ) {
        if self.static_composed == Some((self.static_revision, size)) {
            return;
        }
        if self.static_canvas.width != size.0 as i32 || self.static_canvas.height != size.1 as i32 {
            self.static_canvas = Bitmap32::new(size.0 as i32, size.1 as i32, clear);
        } else {
            self.static_canvas.pixels.fill(clear);
        }
        draw(&mut self.static_canvas);
        self.static_composed = Some((self.static_revision, size));
    }

    pub(crate) fn compose_static(&mut self, size: (u32, u32), stack: &DialogStack) {
        self.compose_static_with(size, CANVAS_BLACK, |canvas| {
            for d in stack.iter() {
                blit(canvas, d.bounds(), d.bitmap());
            }
        });
    }

    pub(crate) fn compose_static_blended(
        &mut self,
        size: (u32, u32),
        stack: &DialogStack,
        clear: u32,
        blend: BlitBlend,
    ) {
        self.compose_static_with(size, clear, |canvas| {
            for d in stack.iter() {
                blit_blended(canvas, d.bounds(), d.bitmap(), d.opacity(), blend);
            }
        });
    }

    pub(crate) fn clone_or_compose_static(
        &self,
        size: (u32, u32),
        clear: u32,
        draw: impl FnOnce(&mut Bitmap32),
    ) -> Bitmap32 {
        if self.static_composed == Some((self.static_revision, size)) {
            self.static_canvas.clone()
        } else {
            let mut b = Bitmap32::new(size.0 as i32, size.1 as i32, clear);
            draw(&mut b);
            b
        }
    }

    pub(crate) fn prologue_scroll(stack: &DialogStack) -> Option<(Rect, f32, i32, bool)> {
        stack.iter().find_map(|d| {
            d.gpu_prologue()
                .map(|(rect, p)| (rect, p.scroll, p.strength, p.is_in_view(rect.height())))
        })
    }
}
