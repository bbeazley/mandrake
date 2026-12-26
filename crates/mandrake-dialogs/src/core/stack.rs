use mandrake_common::FourCC;
use mandrake_session::UiEvent;

use super::dialog::{Dialog, MouseInput, Pointer};
use super::{DOUBLE_CLICK_PIXELS, DOUBLE_CLICK_TICKS, Hit, dialog_flags};
use crate::controls::Key;
use crate::resources::Resources;

#[derive(Default)]
pub struct DialogStack {
    dialogs: Vec<Dialog>,
    pointer: Pointer,
    screen: (i32, i32),
    shift_held: bool,
    now_tick: u64,
    last_press: Option<(u64, i32, i32)>,
    double_clicked: bool,
    newest_item_first: bool,
    multi_panel: bool,
}

impl DialogStack {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn tfl() -> Self {
        Self {
            newest_item_first: true,
            ..Self::default()
        }
    }

    pub const fn is_tfl(&self) -> bool {
        self.newest_item_first
    }

    pub fn m3() -> Self {
        Self {
            multi_panel: true,
            ..Self::default()
        }
    }

    pub fn push(&mut self, mut dialog: Dialog) {
        dialog.newest_item_first = self.newest_item_first;
        dialog.place(self.screen);
        self.dialogs.push(dialog);
    }

    pub fn pop(&mut self) -> Option<Dialog> {
        self.dialogs.pop()
    }

    pub fn clear(&mut self) {
        self.dialogs.clear();
        self.double_clicked = false;
    }

    pub const fn take_double_click(&mut self) -> bool {
        let double = self.double_clicked;
        self.double_clicked = false;
        double
    }

    pub fn is_empty(&self) -> bool {
        self.dialogs.is_empty()
    }

    pub fn bottom(&self) -> Option<&Dialog> {
        self.dialogs.first()
    }

    pub fn top(&self) -> Option<&Dialog> {
        self.dialogs.last()
    }

    pub fn top_mut(&mut self) -> Option<&mut Dialog> {
        self.dialogs.last_mut()
    }

    pub fn find(&self, id: FourCC) -> Option<&Dialog> {
        self.dialogs.iter().rev().find(|d| d.id == id)
    }

    pub fn find_mut(&mut self, id: FourCC) -> Option<&mut Dialog> {
        self.dialogs.iter_mut().rev().find(|d| d.id == id)
    }

    fn active_floor(&self) -> usize {
        if !self.multi_panel {
            return self.dialogs.len().saturating_sub(1);
        }
        self.dialogs
            .iter()
            .rposition(|d| d.visible && d.flags & dialog_flags::MODAL != 0)
            .unwrap_or(0)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Dialog> {
        self.dialogs.iter().filter(|d| d.visible)
    }

    pub fn place(&mut self, size: (i32, i32)) {
        self.screen = size;
        for d in &mut self.dialogs {
            d.place(size);
        }
    }

    pub fn set_shift_held(&mut self, shift: bool) {
        self.shift_held = shift;
    }

    pub const fn shift_held(&self) -> bool {
        self.shift_held
    }

    pub fn event(&mut self, event: &UiEvent, hits: &mut Vec<Hit>) {
        let pointer = &mut self.pointer;
        let mut press = false;
        let mut mouse = false;
        let mut double = false;
        match *event {
            UiEvent::PointerMoved { x, y } => {
                pointer.x = x;
                pointer.y = y;
                mouse = true;
            }
            UiEvent::Button {
                left: true,
                pressed,
            } => {
                press = pressed;
                pointer.held = pressed;
                mouse = true;
                if pressed {
                    let (now, x, y) = (self.now_tick, pointer.x, pointer.y);
                    double = self.last_press.is_some_and(|(t, px, py)| {
                        now <= t + DOUBLE_CLICK_TICKS
                            && (x - px).abs() <= DOUBLE_CLICK_PIXELS
                            && (y - py).abs() <= DOUBLE_CLICK_PIXELS
                    });
                    self.last_press = (!double).then_some((now, x, y));
                    self.double_clicked |= double;
                }
            }
            _ => {}
        }
        let pointer = *pointer;
        if !self.multi_panel {
            let Some(d) = self.dialogs.last_mut().filter(|d| d.visible) else {
                return;
            };
            if d.pending.is_some() {
                return;
            }
            let (x, y) = (pointer.x - d.bounds.left, pointer.y - d.bounds.top);
            match *event {
                UiEvent::Key {
                    key,
                    pressed: true,
                    repeat,
                    shift,
                    alt,
                } => d.key_down(
                    &Key {
                        key,
                        repeat,
                        shift,
                        alt,
                        now_tick: self.now_tick,
                    },
                    hits,
                ),
                UiEvent::Text(ch) => d.text(ch, hits),
                UiEvent::Wheel(delta) => d.wheel(delta, x, y),
                _ if mouse => {
                    let input = MouseInput {
                        shift: self.shift_held,
                        double,
                        now_tick: self.now_tick,
                    };
                    d.mouse(x, y, press, pointer.held, input);
                }
                _ => {}
            }
            return;
        }
        let floor = self.active_floor();
        if self.dialogs[floor..]
            .iter()
            .any(|d| d.visible && d.pending.is_some())
        {
            return;
        }
        match *event {
            UiEvent::Key {
                key,
                pressed: true,
                repeat,
                shift,
                alt,
            } => {
                let k = Key {
                    key,
                    repeat,
                    shift,
                    alt,
                    now_tick: self.now_tick,
                };
                if !repeat {
                    for d in self.dialogs[floor..].iter_mut().rev() {
                        if d.visible && d.press_by_key(&k) {
                            return;
                        }
                    }
                }
                let target = self.dialogs[floor..]
                    .iter()
                    .rposition(|d| d.visible && d.focus != -1)
                    .map(|rel| floor + rel)
                    .or_else(|| {
                        self.dialogs[floor..]
                            .iter()
                            .rposition(|d| d.visible)
                            .map(|rel| floor + rel)
                    });
                if let Some(idx) = target {
                    self.dialogs[idx].key_down(&k, hits);
                }
            }
            UiEvent::Text(ch) => {
                let target = self.dialogs[floor..]
                    .iter()
                    .rposition(|d| d.visible && d.focus != -1)
                    .map(|rel| floor + rel)
                    .or_else(|| {
                        self.dialogs[floor..]
                            .iter()
                            .rposition(|d| d.visible)
                            .map(|rel| floor + rel)
                    });
                if let Some(idx) = target {
                    self.dialogs[idx].text(ch, hits);
                }
            }
            UiEvent::Wheel(delta) => {
                let under = self.dialogs[floor..]
                    .iter()
                    .rposition(|d| {
                        d.visible
                            && d.bounds.contains(pointer.x, pointer.y)
                            && d.hit_test(pointer.x - d.bounds.left, pointer.y - d.bounds.top)
                                .is_some()
                    })
                    .map(|rel| floor + rel)
                    .or_else(|| {
                        self.dialogs[floor..]
                            .iter()
                            .rposition(|d| d.visible && d.focus != -1)
                            .map(|rel| floor + rel)
                    });
                if let Some(idx) = under {
                    let d = &mut self.dialogs[idx];
                    let (x, y) = (pointer.x - d.bounds.left, pointer.y - d.bounds.top);
                    d.wheel(delta, x, y);
                }
            }
            _ if mouse => {
                let tracking_idx = self.dialogs[floor..]
                    .iter()
                    .rposition(|d| d.visible && d.tracking != -1)
                    .map(|rel| floor + rel);
                let target_idx = if let Some(idx) = tracking_idx {
                    Some(idx)
                } else if press {
                    self.dialogs[floor..]
                        .iter()
                        .rposition(|d| {
                            d.visible
                                && d.bounds.contains(pointer.x, pointer.y)
                                && d.hit_test(pointer.x - d.bounds.left, pointer.y - d.bounds.top)
                                    .is_some()
                        })
                        .map(|rel| floor + rel)
                        .or_else(|| {
                            self.dialogs[floor..]
                                .iter()
                                .rposition(|d| d.visible && d.bounds.contains(pointer.x, pointer.y))
                                .map(|rel| floor + rel)
                        })
                } else {
                    None
                };
                if let Some(idx) = target_idx {
                    let input = MouseInput {
                        shift: self.shift_held,
                        double,
                        now_tick: self.now_tick,
                    };
                    let d = &mut self.dialogs[idx];
                    let (x, y) = (pointer.x - d.bounds.left, pointer.y - d.bounds.top);
                    d.mouse(x, y, press, pointer.held, input);
                }
            }
            _ => {}
        }
    }

    pub fn tick(&mut self, ticks: i32, now_tick: u64, hits: &mut Vec<Hit>) {
        self.now_tick = now_tick;
        if ticks <= 0 {
            return;
        }
        for d in self.dialogs.iter_mut().rev() {
            d.tick(ticks, now_tick, hits);
        }
        let (pointer, shift) = (self.pointer, self.shift_held);
        let floor = self.active_floor();
        if self.multi_panel {
            if let Some(d) = self.dialogs[floor..]
                .iter_mut()
                .rev()
                .find(|d| d.visible && d.pending.is_none() && d.tracking != -1)
            {
                let (x, y) = (pointer.x - d.bounds.left, pointer.y - d.bounds.top);
                let input = MouseInput {
                    shift,
                    double: false,
                    now_tick,
                };
                d.mouse(x, y, false, pointer.held, input);
            }
        } else if let Some(d) = self.dialogs.last_mut().filter(|d| d.visible)
            && d.pending.is_none()
            && d.tracking != -1
        {
            let (x, y) = (pointer.x - d.bounds.left, pointer.y - d.bounds.top);
            let input = MouseInput {
                shift,
                double: false,
                now_tick,
            };
            d.mouse(x, y, false, pointer.held, input);
        }
    }

    pub fn redraw_with_static(&mut self, res: &Resources, now_tick: u64) -> (bool, bool) {
        let mut any = false;
        let mut static_any = false;
        for d in &mut self.dialogs {
            if d.is_dirty() {
                static_any |= d.redraw_static(res, now_tick);
                any = true;
            }
        }
        (any, static_any)
    }

    pub fn redraw(&mut self, res: &Resources, now_tick: u64) -> bool {
        self.redraw_with_static(res, now_tick).0
    }
}
