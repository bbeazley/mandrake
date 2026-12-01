use mandrake_common::FourCC;
use mandrake_session::m3::{M3Cutscene, M3CutsceneSlide};
use mandrake_session::{Action, Cutscene, Screen, SoundCue};
use mandrake_tag::Rect;
use mandrake_tag::font::RgbColor;

use super::briefing::FadeHandle;
use super::postgame::{INGE, INGE_PROLOGUE};
use super::{CANVAS, DIBA, advance_prologue_scroll, is_skip_event, set_jpeg_background};
use crate::core::{Dialog, DialogStack, dialog_flags};
use crate::resources::Resources;
use crate::screens::{OpenScreen, ScreenFrame};

const DIBA_BACK: FourCC = FourCC(*b"dib0");
const DIBA_FRONT: FourCC = FourCC(*b"dib1");
const WHITE_TEXT: RgbColor = [0xffff, 0xffff, 0xffff];
const CROSSFADE_MS: u64 = 500;
const FADE_OUT_MS: u64 = 500;
const SOUND_FADE_TICKS: u16 = 15;
const TICKS_PER_SECOND: u64 = 30;

fn open_diba_layer(id: FourCC, res: &mut Resources) -> Option<Dialog> {
    let mut def = res.dialog(DIBA)?;
    def.rect = Rect {
        left: 0,
        top: 0,
        right: CANVAS.0 as i32,
        bottom: CANVAS.1 as i32,
    };
    Some(Dialog::new(&def, id, dialog_flags::NO_BACKGROUND, res))
}

fn open_subtitle_layer(text: &[u8], res: &mut Resources) -> Option<Dialog> {
    let mut def = res.dialog(INGE)?;
    let (w, h) = (def.rect.width(), def.rect.height());
    let cw = CANVAS.0 as i32;
    let ch = CANVAS.1 as i32;
    if w > 0 && h > 0 && (w != cw || h != ch) {
        def.rect = Rect {
            left: 0,
            top: 0,
            right: cw,
            bottom: ch,
        };
        for item in &mut def.items {
            item.rect = Rect {
                left: item.rect.left * cw / w,
                top: item.rect.top * ch / h,
                right: item.rect.right * cw / w,
                bottom: item.rect.bottom * ch / h,
            };
        }
    }
    if let Some(item) = def.items.iter_mut().find(|i| i.id == INGE_PROLOGUE as u32) {
        item.rect.top = ch - ch / 4;
        item.rect.bottom = ch;
    }
    let mut inge = Dialog::new(
        &def,
        INGE,
        dialog_flags::CENTERED | dialog_flags::TRANSPARENT | dialog_flags::NO_BACKGROUND,
        res,
    );
    let family = res
        .m3_font(5)
        .or_else(|| res.m3_font(4))
        .or_else(|| res.m3_font(3))
        .or_else(|| res.font(4))
        .cloned();
    if let (Some(family), Some((item, prol))) = (
        family,
        inge.control_mut(INGE_PROLOGUE)
            .and_then(|c| c.prologue_mut()),
    ) {
        prol.set_data(item, WHITE_TEXT, &family, text, res);
    }
    Some(inge)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    FadeIn { idx: usize },
    Hold { idx: usize },
    FadeOut,
    Done,
}

struct CutsceneScreen {
    tag: FourCC,
    audio: Option<FourCC>,
    slides: Vec<M3CutsceneSlide>,
    scroll_step_ticks: i32,
    has_text: bool,
    started: bool,
    clock_ms: Option<u64>,
    phase_start_ms: u64,
    credit: i32,
    phase: Phase,
    done_sent: bool,
    fade: FadeHandle,
}

impl CutsceneScreen {
    fn setup_stack(cs: &M3Cutscene, res: &mut Resources, stack: &mut DialogStack) -> bool {
        stack.clear();
        if let Some(mut back) = open_diba_layer(DIBA_BACK, res) {
            back.set_opacity(255);
            stack.push(back);
        }
        if let Some(mut front) = open_diba_layer(DIBA_FRONT, res) {
            if let Some(first) = cs.slides.first() {
                set_jpeg_background(&mut front, first.jpeg, res);
            }
            front.set_opacity(0);
            stack.push(front);
        }
        if let Some(text) = &cs.text
            && let Some(inge) = open_subtitle_layer(&text.0, res)
        {
            stack.push(inge);
            true
        } else {
            false
        }
    }

    fn reset_for(&mut self, cs: &M3Cutscene, res: &mut Resources, stack: &mut DialogStack) {
        self.tag = cs.tag;
        self.audio = cs.audio;
        self.slides = cs.slides.clone();
        self.scroll_step_ticks = cs.scroll_step_ticks.max(1);
        self.has_text = Self::setup_stack(cs, res, stack);
        self.started = false;
        self.clock_ms = None;
        self.phase_start_ms = 0;
        self.credit = 0;
        self.phase = if self.slides.is_empty() {
            Phase::Done
        } else {
            Phase::FadeIn { idx: 0 }
        };
        self.done_sent = false;
        self.fade.set(0.0);
    }

    fn finish(&mut self, out: &mut mandrake_session::FrameOutput) {
        self.phase = Phase::Done;
        if !self.done_sent {
            self.done_sent = true;
            out.sounds.push(SoundCue::FadeOut {
                ticks: SOUND_FADE_TICKS,
            });
            out.actions.push(Action::NarrationDone);
        }
    }
}

pub(crate) fn open_with_fade(
    data: &Cutscene,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> (
    Option<Box<dyn OpenScreen>>,
    Option<super::briefing::BackdropState>,
    Option<FadeHandle>,
) {
    let Some(cs) = data.m3.as_ref() else {
        return (None, None, None);
    };
    let fade = FadeHandle::new(0.0);
    let has_text = CutsceneScreen::setup_stack(cs, res, stack);
    let screen = CutsceneScreen {
        tag: cs.tag,
        audio: cs.audio,
        slides: cs.slides.clone(),
        scroll_step_ticks: cs.scroll_step_ticks.max(1),
        has_text,
        started: false,
        clock_ms: None,
        phase_start_ms: 0,
        credit: 0,
        phase: if cs.slides.is_empty() {
            Phase::Done
        } else {
            Phase::FadeIn { idx: 0 }
        },
        done_sent: false,
        fade: fade.clone(),
    };
    (Some(Box::new(screen)), None, Some(fade))
}

impl OpenScreen for CutsceneScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Cutscene(data) = screen else {
            return;
        };
        let Some(cs) = data.m3.as_ref() else {
            self.finish(frame.out);
            return;
        };
        if cs.tag != self.tag {
            self.reset_for(cs, frame.res, frame.stack);
        }

        let now_ms = frame.input.now_ms;
        let double_click = frame.stack.take_double_click();

        if !self.started {
            self.started = true;
            self.clock_ms = Some(now_ms);
            self.phase_start_ms = now_ms;
            if let Some(audio) = self.audio {
                frame.out.sounds.push(SoundCue::Narration(audio));
            }
        }

        if frame.input.events.iter().any(is_skip_event) || double_click {
            self.finish(frame.out);
            return;
        }

        if self.has_text
            && let Some(inge) = frame.stack.find_mut(INGE)
        {
            let elapsed_ms = now_ms.saturating_sub(self.clock_ms.unwrap_or(now_ms));
            let canvas_scale = CANVAS.1 as f32 / 480.0;
            let px_per_sec =
                (TICKS_PER_SECOND as f32 / self.scroll_step_ticks as f32) * canvas_scale;
            advance_prologue_scroll(
                inge,
                INGE_PROLOGUE,
                &mut self.credit,
                frame.ticks,
                self.scroll_step_ticks,
                elapsed_ms,
                px_per_sec,
            );
        }

        match self.phase {
            Phase::FadeIn { idx } => {
                let elapsed = now_ms.saturating_sub(self.phase_start_ms);
                let frac = (elapsed as f32 / CROSSFADE_MS as f32).clamp(0.0, 1.0);
                if elapsed >= CROSSFADE_MS {
                    let jpeg = self.slides[idx].jpeg;
                    if let Some(back) = frame.stack.find_mut(DIBA_BACK) {
                        set_jpeg_background(back, jpeg, frame.res);
                        back.set_opacity(255);
                    }
                    if let Some(front) = frame.stack.find_mut(DIBA_FRONT) {
                        front.set_opacity(0);
                    }
                    self.phase = Phase::Hold { idx };
                    self.phase_start_ms = now_ms;
                } else if let Some(front) = frame.stack.find_mut(DIBA_FRONT) {
                    front.set_opacity((frac * 255.0).round() as u8);
                }
            }
            Phase::Hold { idx } => {
                let hold_ms = u64::from(self.slides[idx].hold_ticks) * 1000 / TICKS_PER_SECOND;
                if now_ms.saturating_sub(self.phase_start_ms) >= hold_ms {
                    if let Some(next_slide) = self.slides.get(idx + 1) {
                        let next_jpeg = next_slide.jpeg;
                        if let Some(front) = frame.stack.find_mut(DIBA_FRONT) {
                            set_jpeg_background(front, next_jpeg, frame.res);
                            front.set_opacity(0);
                        }
                        self.phase = Phase::FadeIn { idx: idx + 1 };
                        self.phase_start_ms = now_ms;
                    } else {
                        self.phase = Phase::FadeOut;
                        self.phase_start_ms = now_ms;
                    }
                }
            }
            Phase::FadeOut => {
                let elapsed = now_ms.saturating_sub(self.phase_start_ms);
                let frac = (elapsed as f32 / FADE_OUT_MS as f32).clamp(0.0, 1.0);
                self.fade.set(frac);
                if elapsed >= FADE_OUT_MS {
                    self.finish(frame.out);
                }
            }
            Phase::Done => {
                self.finish(frame.out);
            }
        }
    }
}
