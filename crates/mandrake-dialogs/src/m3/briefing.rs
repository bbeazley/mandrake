use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use mandrake_common::FourCC;
use mandrake_session::{Action, Briefing, Screen, SoundCue};
use mandrake_tag::font::{self, Bitmap32, RgbColor};
use mandrake_tag::m3::M3JpegTag;
use mandrake_tag::{DialogDefinition, Rect};
use mandrake_view::interface_bitmap::{InterfaceArt, StoredBitmap};
use mandrake_view::interface_picture::BackdropGpuLayer;

use super::{
    CANVAS, DIBA, advance_prologue_scroll, decode_art_frame_rgba, is_skip_event, open_panel,
    resample_rgba_crop, set_jpeg_background,
};
use crate::core::{Dialog, DialogStack, dialog_flags};
use crate::resources::Resources;
use crate::screens::briefing::{image_at, image_times};
use crate::screens::{OpenScreen, ScreenFrame};

pub const PRDI: FourCC = FourCC(*b"prdi");
pub const WORLD_MAP_JPEG: FourCC = FourCC(*b"mymj");
pub const PICTURE_DIALOG: FourCC = FourCC(*b"m3bp");

pub const BLACK: i16 = 1;
const HIDDEN_BITMAP: i16 = 2;
pub const TEXT: i16 = 3;
pub const TITLE: i16 = 4;
pub const IMAGE: i16 = 5;
pub const MAP_OVER: i16 = 6;

const WHITE: RgbColor = [0xffff, 0xffff, 0xffff];
const PICTURE_OPACITY: u8 = 230;
const PICTURE_LEFT: i32 = 25;
const PICTURE_TOP: i32 = 72;
const SCROLL_STEP_TICKS: i32 = 3;
const SCROLL_PX_PER_SEC: f32 = 1200.0 / 768.0 * 10.0;
const SOUND_FADE_TICKS: u16 = 15;
const MAP_ZOOM_ADD: f32 = 15.0;
pub const CROSSFADE_MS: u64 = 1000;
const CROSSFADE_STEP_MS: u64 = 33;
pub const FADE_IN_MS: u64 = 1000;
pub const FADE_HOLD_MS: u64 = 2000;
pub const FADE_OUT_MS: u64 = 1500;

#[derive(Clone)]
pub(crate) struct FadeHandle(Arc<AtomicU32>);

impl FadeHandle {
    pub(crate) fn new(initial: f32) -> Self {
        Self(Arc::new(AtomicU32::new(initial.clamp(0.0, 1.0).to_bits())))
    }

    pub(crate) fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    pub(crate) fn set(&self, alpha: f32) {
        self.0
            .store(alpha.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
}

pub fn fade_in_alpha(elapsed_ms: u64) -> f32 {
    (1.0 - elapsed_ms as f32 / FADE_IN_MS as f32).clamp(0.0, 1.0)
}

pub fn fade_out_alpha(elapsed_ms: u64) -> f32 {
    (elapsed_ms as f32 / FADE_OUT_MS as f32).clamp(0.0, 1.0)
}

static NEXT_BACKDROP_GENERATION: AtomicU64 = AtomicU64::new(1);

const BRIEFING_TEXT_FONT_SLOT: usize = 5;
const BRIEFING_TEXT_FALLBACK_SLOT: usize = 3;
const BRIEFING_TITLE_FONT_SLOT: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapZoom {
    pub target_x: f32,
    pub target_y: f32,
    pub duration_secs: f32,
}

impl MapZoom {
    pub fn from_mesh(data: &[u8]) -> Option<Self> {
        let i32_at = |o: usize| -> Option<i32> {
            let b: [u8; 4] = data.get(o..o + 4)?.try_into().ok()?;
            Some(i32::from_be_bytes(b))
        };
        let target_x = i32_at(0x218)? as f32;
        let target_y = i32_at(0x21c)? as f32;
        let duration_secs = i32_at(0x220)? as f32 / 65536.0;
        if duration_secs <= 0.0 {
            return None;
        }
        Some(Self {
            target_x,
            target_y,
            duration_secs,
        })
    }

    pub fn scale_at(&self, elapsed_ms: u64) -> f32 {
        if self.duration_secs <= 0.0 {
            return 1.0;
        }
        let progress = ((elapsed_ms as f32 / 1000.0) / self.duration_secs).clamp(0.0, 1.0);
        1.0 + MAP_ZOOM_ADD * progress
    }

    pub fn source_rect(&self, elapsed_ms: u64, img_w: u32, img_h: u32) -> [f32; 4] {
        let scale = self.scale_at(elapsed_ms);
        let cw = CANVAS.0 as f32;
        let ch = CANVAS.1 as f32;
        let px = self.target_x.clamp(0.0, cw);
        let py = self.target_y.clamp(0.0, ch);
        let c_left = px - px / scale;
        let c_right = px + (cw - px) / scale;
        let c_top = py - py / scale;
        let c_bottom = py + (ch - py) / scale;
        let sx = img_w as f32 / cw;
        let sy = img_h as f32 / ch;
        [c_left * sx, c_top * sy, c_right * sx, c_bottom * sy]
    }

    pub fn uv_crop(&self, elapsed_ms: u64) -> [f32; 4] {
        let [left, top, right, bottom] = self.source_rect(elapsed_ms, CANVAS.0, CANVAS.1);
        let cw = CANVAS.0 as f32;
        let ch = CANVAS.1 as f32;
        [left / cw, top / ch, right / cw, bottom / ch]
    }
}

pub(crate) struct BackdropState {
    generation: u64,
    map: WorldMap,
    zoom: MapZoom,
    clock_ms: Option<u64>,
    now_ms: u64,
}

impl BackdropState {
    pub(crate) fn advance(&mut self, now_ms: u64) {
        self.clock_ms.get_or_insert(now_ms);
        self.now_ms = now_ms;
    }

    fn elapsed_ms(&self) -> u64 {
        self.now_ms
            .saturating_sub(self.clock_ms.unwrap_or(self.now_ms))
    }

    pub(crate) fn gpu_layer(&self) -> BackdropGpuLayer<'_> {
        BackdropGpuLayer {
            generation: self.generation,
            width: self.map.width,
            height: self.map.height,
            rgba: &self.map.pixels,
            uv_crop: self.zoom.uv_crop(self.elapsed_ms()),
        }
    }

    pub(crate) fn render_bitmap(&self, size: (u32, u32)) -> Bitmap32 {
        let rect = self
            .zoom
            .source_rect(self.elapsed_ms(), self.map.width, self.map.height);
        let mut rgba = Vec::new();
        self.map
            .sample_crop(rect, size.0 as usize, size.1 as usize, &mut rgba);
        let mut bitmap = Bitmap32::new(size.0 as i32, size.1 as i32, 0xff00_0000);
        for (dst, px) in bitmap.pixels.iter_mut().zip(rgba.as_chunks::<4>().0) {
            *dst = (u32::from(px[3]) << 24)
                | (u32::from(px[0]) << 16)
                | (u32::from(px[1]) << 8)
                | u32::from(px[2]);
        }
        bitmap
    }
}

pub fn crossfade_alpha(elapsed_ms: u64) -> f32 {
    (elapsed_ms as f32 / CROSSFADE_MS as f32).clamp(0.0, 1.0)
}

pub fn blend_rgba(prev: &[u8], next: &[u8], alpha: f32, out: &mut Vec<u8>) {
    let len = prev.len().min(next.len());
    out.resize(len, 0);
    let w = (alpha.clamp(0.0, 1.0) * 256.0).round() as u32;
    let inv = 256 - w;
    for ((dst, &p), &n) in out.iter_mut().zip(prev).zip(next) {
        *dst = ((u32::from(p) * inv + u32::from(n) * w + 128) >> 8) as u8;
    }
}

struct WorldMap {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl WorldMap {
    fn decode(res: &Resources) -> Option<Self> {
        let bytes = res.tag(FourCC(*b"jpeg"), WORLD_MAP_JPEG)?;
        let tag = M3JpegTag::from_bytes(&bytes).ok()?;
        let decoded = tag.decode_rgba().ok()?;
        let width = u32::from(decoded.width);
        let height = u32::from(decoded.height);
        if width == 0 || height == 0 {
            return None;
        }
        Some(Self {
            width,
            height,
            pixels: decoded.pixels,
        })
    }

    fn sample_crop(&self, rect: [f32; 4], dst_w: usize, dst_h: usize, out: &mut Vec<u8>) {
        resample_rgba_crop(
            &self.pixels,
            self.width as usize,
            self.height as usize,
            rect,
            dst_w,
            dst_h,
            true,
            out,
        );
    }
}

struct PictureFrame {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn picture_bitmap(art: &InterfaceArt, index: usize) -> Option<&StoredBitmap> {
    art.bitmap(index as i32, 0, 0)
        .or_else(|| art.bitmap(0, 0, index as i32))
        .map(|(bm, _)| bm)
}

fn decode_picture_frame(art: &InterfaceArt, index: usize) -> Option<PictureFrame> {
    let bm = picture_bitmap(art, index)?;
    let (width, height, rgba) = decode_art_frame_rgba(art, bm)?;
    Some(PictureFrame {
        width,
        height,
        rgba,
    })
}

fn resample_rgba_to_size(frame: PictureFrame, dst_w: u32, dst_h: u32) -> Option<PictureFrame> {
    if frame.width == 0 || frame.height == 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    if frame.width == dst_w && frame.height == dst_h {
        let expected = (frame.width as usize)
            .checked_mul(frame.height as usize)
            .and_then(|n| n.checked_mul(4))?;
        return (frame.rgba.len() >= expected).then_some(frame);
    }
    let (sw, sh) = (frame.width as usize, frame.height as usize);
    let (dw, dh) = (dst_w as usize, dst_h as usize);
    let mut out = Vec::new();
    if !resample_rgba_crop(
        &frame.rgba,
        sw,
        sh,
        [0.0, 0.0, sw as f32, sh as f32],
        dw,
        dh,
        false,
        &mut out,
    ) {
        return None;
    }
    Some(PictureFrame {
        width: dst_w,
        height: dst_h,
        rgba: out,
    })
}

fn make_picture_dialog(frame: &PictureFrame, res: &mut Resources) -> Dialog {
    let def = DialogDefinition {
        version: 0,
        rect: Rect::new(
            PICTURE_TOP,
            PICTURE_LEFT,
            PICTURE_TOP.saturating_add(frame.height.min(i32::MAX as u32) as i32),
            PICTURE_LEFT.saturating_add(frame.width.min(i32::MAX as u32) as i32),
        ),
        items: Vec::new(),
    };
    let mut dialog = Dialog::new(&def, PICTURE_DIALOG, dialog_flags::NO_BACKGROUND, res);
    dialog.set_opacity(PICTURE_OPACITY);
    dialog.set_background_rgba(frame.width, frame.height, &frame.rgba);
    dialog
}

fn scale_rect_to_canvas(rect: Rect, src_w: i32, src_h: i32) -> Rect {
    if src_w <= 0 || src_h <= 0 {
        return rect;
    }
    let dst_w = i64::from(CANVAS.0);
    let dst_h = i64::from(CANVAS.1);
    let sw = i64::from(src_w);
    let sh = i64::from(src_h);
    let scale = |v: i32, num: i64, den: i64| -> i32 {
        (i64::from(v) * num / den).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    };
    Rect::new(
        scale(rect.top, dst_h, sh),
        scale(rect.left, dst_w, sw),
        scale(rect.bottom, dst_h, sh),
        scale(rect.right, dst_w, sw),
    )
}

fn open_scaled_prdi(res: &mut Resources, pic_right: Option<i32>) -> Option<Dialog> {
    let mut def = res.dialog(PRDI)?;
    let (w, h) = (def.rect.width(), def.rect.height());
    if w > 0 && h > 0 && (w != CANVAS.0 as i32 || h != CANVAS.1 as i32) {
        def.rect = scale_rect_to_canvas(def.rect, w, h);
        for item in &mut def.items {
            item.rect = scale_rect_to_canvas(item.rect, w, h);
        }
    }
    if let Some(pic_right) = pic_right
        && let Some(text_item) = def.items.iter_mut().find(|i| i.id == TEXT as u32)
        && text_item.rect.left > pic_right
    {
        let gap = text_item.rect.left - pic_right;
        text_item.rect.left = pic_right + gap / 2;
    }
    Some(Dialog::new(
        &def,
        PRDI,
        dialog_flags::TRANSPARENT | dialog_flags::NO_BACKGROUND,
        res,
    ))
}

pub fn open(
    data: &Briefing,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    open_with_backdrop(data, res, stack).0
}

pub(crate) fn open_with_backdrop(
    data: &Briefing,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> (
    Option<Box<dyn OpenScreen>>,
    Option<BackdropState>,
    Option<FadeHandle>,
) {
    let art = data.art.and_then(|id| res.art(id));
    let map_zoom = data
        .narration
        .and_then(|level| res.tag(FourCC(*b"mesh"), level))
        .and_then(|bytes| MapZoom::from_mesh(&bytes));
    let world_map = if map_zoom.is_some() {
        WorldMap::decode(res)
    } else {
        None
    };

    let backdrop = if let (Some(zoom), Some(map)) = (map_zoom, world_map) {
        Some(BackdropState {
            generation: NEXT_BACKDROP_GENERATION.fetch_add(1, Ordering::Relaxed),
            map,
            zoom,
            clock_ms: None,
            now_ms: 0,
        })
    } else {
        if let Some(mut diba) = open_panel(DIBA, None, 0, res) {
            set_jpeg_background(&mut diba, WORLD_MAP_JPEG, res);
            stack.push(diba);
        }
        None
    };

    let current_pic = art.as_ref().and_then(|a| decode_picture_frame(a, 0));
    let pic_right = current_pic.as_ref().map(|f| PICTURE_LEFT + f.width as i32);

    if let Some(mut prdi) = open_scaled_prdi(res, pic_right) {
        for id in [BLACK, HIDDEN_BITMAP, IMAGE, MAP_OVER] {
            prdi.set_visible(id, false);
        }
        prdi.set_enabled(MAP_OVER, false);

        let title_font = res
            .m3_font(BRIEFING_TITLE_FONT_SLOT)
            .or_else(|| res.font(3))
            .cloned();
        if let Some((item, title)) = prdi.control_mut(TITLE).and_then(|c| c.static_text_mut()) {
            title.set_text(item, &data.title.0);
            title.set_appearance(item, title_font, font::STYLE_PLAIN, Some(WHITE), None);
        }

        let text_font = res
            .m3_font(BRIEFING_TEXT_FONT_SLOT)
            .or_else(|| res.m3_font(BRIEFING_TEXT_FALLBACK_SLOT))
            .or_else(|| res.font(4))
            .cloned();
        if let (Some(family), Some((item, prol))) = (
            text_font,
            prdi.control_mut(TEXT).and_then(|c| c.prologue_mut()),
        ) {
            prol.set_data(item, WHITE, &family, &data.text.0, res);
        }

        stack.push(prdi);
    }

    let times = art
        .as_ref()
        .and_then(|a| a.coll.sequence(0))
        .map(|s| image_times(&s.name))
        .unwrap_or_default();

    if let Some(frame) = current_pic.as_ref() {
        stack.push(make_picture_dialog(frame, res));
    }

    let fade = FadeHandle::new(1.0);
    let screen: Box<dyn OpenScreen> = Box::new(BriefingScreen {
        art,
        times,
        image: Some(0),
        current_pic,
        fade_from: None,
        pic_scratch: Vec::new(),
        narration: data.narration,
        started: false,
        narration_heard: false,
        clock_ms: None,
        credit: 0,
        end_phase: EndPhase::Playing,
        fade: fade.clone(),
        done_sent: false,
    });
    (Some(screen), backdrop, Some(fade))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndPhase {
    Playing,
    Hold { started_ms: u64 },
    FadeOut { started_ms: u64 },
    Over,
}

struct CrossfadeState {
    prev: PictureFrame,
    start_ms: u64,
    last_step_ms: u64,
}

struct BriefingScreen {
    art: Option<Arc<InterfaceArt>>,
    times: Vec<i32>,
    image: Option<usize>,
    current_pic: Option<PictureFrame>,
    fade_from: Option<CrossfadeState>,
    pic_scratch: Vec<u8>,
    narration: Option<FourCC>,
    started: bool,
    narration_heard: bool,
    clock_ms: Option<u64>,
    credit: i32,
    end_phase: EndPhase,
    fade: FadeHandle,
    done_sent: bool,
}

impl BriefingScreen {
    fn update_picture(&mut self, stack: &mut DialogStack, now_ms: u64) {
        if let Some(art) = self.art.as_ref()
            && !self.times.is_empty()
        {
            let elapsed = now_ms.saturating_sub(self.clock_ms.unwrap_or(now_ms)) as i32;
            let index = image_at(&self.times, elapsed);
            if self.image != Some(index) {
                self.image = Some(index);
                if let Some(raw_next) = decode_picture_frame(art, index) {
                    let next_frame = if let Some(prev) = self.current_pic.as_ref() {
                        resample_rgba_to_size(raw_next, prev.width, prev.height)
                    } else {
                        Some(raw_next)
                    };
                    if let Some(next_frame) = next_frame {
                        let prev_frame = self.current_pic.replace(next_frame);
                        if let Some(prev) = prev_frame {
                            self.fade_from = Some(CrossfadeState {
                                prev,
                                start_ms: now_ms,
                                last_step_ms: now_ms,
                            });
                        } else if let (Some(pic), Some(cur)) =
                            (stack.find_mut(PICTURE_DIALOG), self.current_pic.as_ref())
                        {
                            pic.set_background_rgba(cur.width, cur.height, &cur.rgba);
                        }
                    }
                }
            }
        }

        let Some(state) = self.fade_from.as_mut() else {
            return;
        };
        let Some(cur) = self.current_pic.as_ref() else {
            self.fade_from = None;
            return;
        };
        let alpha = crossfade_alpha(now_ms.saturating_sub(state.start_ms));
        if alpha >= 1.0 || state.prev.width != cur.width || state.prev.height != cur.height {
            if let Some(pic) = stack.find_mut(PICTURE_DIALOG) {
                pic.set_background_rgba(cur.width, cur.height, &cur.rgba);
            }
            self.fade_from = None;
        } else if alpha > 0.0 && now_ms.saturating_sub(state.last_step_ms) >= CROSSFADE_STEP_MS {
            state.last_step_ms = now_ms;
            blend_rgba(&state.prev.rgba, &cur.rgba, alpha, &mut self.pic_scratch);
            if let Some(pic) = stack.find_mut(PICTURE_DIALOG) {
                pic.set_background_rgba(cur.width, cur.height, &self.pic_scratch);
            }
        }
    }
}

impl OpenScreen for BriefingScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        if !matches!(screen, Screen::Briefing(_)) {
            return;
        }
        let now_ms = frame.input.now_ms;
        let sound_busy = frame.input.sound_busy;
        let double_click = frame.stack.take_double_click();

        let just_started = !self.started;
        if just_started {
            self.started = true;
            self.clock_ms = Some(now_ms);
            if let Some(narration) = self.narration {
                frame.out.sounds.push(SoundCue::Narration(narration));
            }
        }

        if frame.input.events.iter().any(is_skip_event) || double_click {
            self.end_phase = EndPhase::Over;
            self.fade.set(1.0);
        } else if self.end_phase != EndPhase::Over {
            if !matches!(self.end_phase, EndPhase::FadeOut { .. }) {
                self.update_picture(frame.stack, now_ms);
            }
            let mut text_done = true;
            if let Some(dialog) = frame.stack.find_mut(PRDI) {
                let elapsed_ms = now_ms.saturating_sub(self.clock_ms.unwrap_or(now_ms));
                text_done = advance_prologue_scroll(
                    dialog,
                    TEXT,
                    &mut self.credit,
                    frame.ticks,
                    SCROLL_STEP_TICKS,
                    elapsed_ms,
                    SCROLL_PX_PER_SEC,
                );
            }
            if !just_started && self.narration.is_some() && sound_busy {
                self.narration_heard = true;
            }
            if self.end_phase == EndPhase::Playing && !just_started {
                let narration_finished = self.narration_heard && !sound_busy;
                let fallback_finished = !self.narration_heard && text_done && !sound_busy;
                if narration_finished || fallback_finished {
                    self.end_phase = EndPhase::Hold { started_ms: now_ms };
                }
            }
            if let EndPhase::Hold { started_ms } = self.end_phase
                && now_ms.saturating_sub(started_ms) >= FADE_HOLD_MS
            {
                self.end_phase = EndPhase::FadeOut {
                    started_ms: started_ms.saturating_add(FADE_HOLD_MS),
                };
            }
            match self.end_phase {
                EndPhase::Playing | EndPhase::Hold { .. } => {
                    let elapsed = now_ms.saturating_sub(self.clock_ms.unwrap_or(now_ms));
                    self.fade.set(fade_in_alpha(elapsed));
                }
                EndPhase::FadeOut { started_ms } => {
                    let alpha = fade_out_alpha(now_ms.saturating_sub(started_ms));
                    self.fade.set(alpha);
                    if alpha >= 1.0 {
                        self.end_phase = EndPhase::Over;
                    }
                }
                EndPhase::Over => {
                    self.fade.set(1.0);
                }
            }
        }

        if self.end_phase == EndPhase::Over && !self.done_sent {
            self.done_sent = true;
            frame.out.sounds.push(SoundCue::FadeOut {
                ticks: SOUND_FADE_TICKS,
            });
            frame.out.actions.push(Action::BriefingDone);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_rgba_to_size_and_scale_rect_guard_malformed_inputs() {
        let empty = PictureFrame {
            width: 0,
            height: 2,
            rgba: Vec::new(),
        };
        assert!(resample_rgba_to_size(empty, 4, 4).is_none());

        let truncated = PictureFrame {
            width: 2,
            height: 2,
            rgba: vec![255u8; 8],
        };
        assert!(resample_rgba_to_size(truncated, 4, 4).is_none());

        let valid = PictureFrame {
            width: 2,
            height: 2,
            rgba: vec![255u8; 16],
        };
        assert!(resample_rgba_to_size(valid, 0, 4).is_none());

        let oversized = PictureFrame {
            width: 2,
            height: 2,
            rgba: vec![255u8; 16],
        };
        assert!(
            resample_rgba_to_size(oversized, (super::super::MAX_IMAGE_DIM + 1) as u32, 2).is_none()
        );

        let extreme = Rect::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        let scaled = scale_rect_to_canvas(extreme, 640, 480);
        assert_eq!(scaled.top, i32::MIN);
        assert_eq!(scaled.bottom, i32::MAX);
        assert_eq!(scale_rect_to_canvas(extreme, 0, 480), extreme);
    }

    #[test]
    fn crossfade_recomposition_is_throttled_at_240hz() {
        let mut res = Resources::from_source(|_, _| None);
        let mut stack = DialogStack::m3();
        let prev = PictureFrame {
            width: 4,
            height: 4,
            rgba: vec![0u8; 64],
        };
        let next = PictureFrame {
            width: 4,
            height: 4,
            rgba: vec![255u8; 64],
        };
        stack.push(make_picture_dialog(&prev, &mut res));
        let _ = stack.redraw_with_static(&res, 0);

        let mut screen = BriefingScreen {
            art: None,
            times: Vec::new(),
            image: Some(1),
            current_pic: Some(next),
            fade_from: Some(CrossfadeState {
                prev,
                start_ms: 1000,
                last_step_ms: 1000,
            }),
            pic_scratch: Vec::new(),
            narration: None,
            started: true,
            narration_heard: false,
            clock_ms: Some(0),
            credit: 0,
            end_phase: EndPhase::Playing,
            fade: FadeHandle::new(0.0),
            done_sent: false,
        };

        let mut redraws = 0u32;
        for step in 1..=250u64 {
            let now_ms = 1000 + step * 4;
            screen.update_picture(&mut stack, now_ms);
            let (_, static_dirty) = stack.redraw_with_static(&res, now_ms * 30 / 1000);
            if static_dirty {
                redraws += 1;
            }
        }
        assert!(
            screen.fade_from.is_none(),
            "crossfade should finish after 1000 ms"
        );
        assert!(
            (25..=35).contains(&redraws),
            "expected ~30 Hz throttled crossfade redraws over 1s at 240 Hz, got {redraws}"
        );
    }

    #[test]
    fn map_zoom_from_mesh_parses_target_and_fixed_point_duration() {
        let mut mesh = vec![0u8; 0x228];
        mesh[0x218..0x21c].copy_from_slice(&1285i32.to_be_bytes());
        mesh[0x21c..0x220].copy_from_slice(&412i32.to_be_bytes());
        mesh[0x220..0x224].copy_from_slice(&(1500i32 * 65536).to_be_bytes());

        let zoom = MapZoom::from_mesh(&mesh).expect("valid zoom");
        assert_eq!(zoom.target_x, 1285.0);
        assert_eq!(zoom.target_y, 412.0);
        assert!((zoom.duration_secs - 1500.0).abs() < 1e-4);

        mesh[0x220..0x224].copy_from_slice(&0i32.to_be_bytes());
        assert!(MapZoom::from_mesh(&mesh).is_none());
    }

    #[test]
    fn map_zoom_source_rect_stays_in_bounds_and_pins_target_point() {
        let zoom = MapZoom {
            target_x: 1285.0,
            target_y: 412.0,
            duration_secs: 1500.0,
        };
        let r0 = zoom.source_rect(0, 1600, 1200);
        assert!((r0[0] - 0.0).abs() < 1e-3);
        assert!((r0[1] - 0.0).abs() < 1e-3);
        assert!((r0[2] - 1600.0).abs() < 1e-3);
        assert!((r0[3] - 1200.0).abs() < 1e-3);

        let r30 = zoom.source_rect(30_000, 1600, 1200);
        let scale = zoom.scale_at(30_000);
        assert!((scale - 1.3).abs() < 1e-4);
        assert!(r30[0] > 0.0 && r30[2] < 1600.0);
        assert!(r30[1] > 0.0 && r30[3] < 1200.0);
        assert!(((r30[2] - r30[0]) - 1600.0 / scale).abs() < 1e-2);
        assert!(((r30[3] - r30[1]) - 1200.0 / scale).abs() < 1e-2);

        let tx_frac = zoom.target_x / 1600.0;
        let ty_frac = zoom.target_y / 1200.0;
        let mapped_x = r30[0] + (r30[2] - r30[0]) * tx_frac;
        let mapped_y = r30[1] + (r30[3] - r30[1]) * ty_frac;
        assert!((mapped_x - zoom.target_x).abs() < 1e-2);
        assert!((mapped_y - zoom.target_y).abs() < 1e-2);

        let uv0 = zoom.uv_crop(0);
        assert_eq!(uv0, [0.0, 0.0, 1.0, 1.0]);
        let uv15 = zoom.uv_crop(15_000);
        let uv30 = zoom.uv_crop(30_000);
        assert!(uv0[0] < uv15[0] && uv15[0] < uv30[0]);
        assert!(uv0[1] < uv15[1] && uv15[1] < uv30[1]);
        assert!(uv0[2] > uv15[2] && uv15[2] > uv30[2]);
        assert!(uv0[3] > uv15[3] && uv15[3] > uv30[3]);
    }

    #[test]
    fn crossfade_alpha_and_rgba_blend_interpolate_linearly() {
        assert_eq!(crossfade_alpha(0), 0.0);
        assert!((crossfade_alpha(CROSSFADE_MS / 2) - 0.5).abs() < 1e-5);
        assert_eq!(crossfade_alpha(CROSSFADE_MS), 1.0);
        assert_eq!(crossfade_alpha(CROSSFADE_MS * 3), 1.0);

        let prev = [100u8, 200, 0, 255];
        let next = [200u8, 100, 254, 255];
        let mut out = Vec::new();
        blend_rgba(&prev, &next, 0.0, &mut out);
        assert_eq!(out, prev);
        blend_rgba(&prev, &next, 1.0, &mut out);
        assert_eq!(out, next);
        blend_rgba(&prev, &next, 0.5, &mut out);
        assert_eq!(out, [150, 150, 127, 255]);
    }

    #[test]
    fn world_map_crop_samples_target_quadrant() {
        let map = WorldMap {
            width: 2,
            height: 2,
            pixels: vec![10, 0, 0, 255, 200, 0, 0, 255, 0, 10, 0, 255, 0, 200, 0, 255],
        };
        let mut out = Vec::new();
        map.sample_crop([1.0, 0.0, 2.0, 1.0], 2, 2, &mut out);
        assert_eq!(out.len(), 16);
        assert_eq!(&out[0..4], &[153, 0, 0, 255]);
        assert_eq!(&out[4..8], &[200, 0, 0, 255]);
    }

    #[test]
    fn fade_in_and_fade_out_alpha_interpolate_linearly() {
        assert_eq!(fade_in_alpha(0), 1.0);
        assert!((fade_in_alpha(FADE_IN_MS / 2) - 0.5).abs() < 1e-5);
        assert_eq!(fade_in_alpha(FADE_IN_MS), 0.0);
        assert_eq!(fade_in_alpha(FADE_IN_MS * 3), 0.0);

        assert_eq!(fade_out_alpha(0), 0.0);
        assert!((fade_out_alpha(FADE_OUT_MS / 2) - 0.5).abs() < 1e-5);
        assert_eq!(fade_out_alpha(FADE_OUT_MS), 1.0);
        assert_eq!(fade_out_alpha(FADE_OUT_MS * 3), 1.0);
    }
}
