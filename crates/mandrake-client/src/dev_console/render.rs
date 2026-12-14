use mandrake_render::overlay::{OverlayDraw, OverlayImage, OverlayLayer, OverlayRenderer};
use mandrake_tag::Rect;
use mandrake_tag::font::{
    Bitmap32, FontFamily, RgbColor, STYLE_PLAIN, TextClip, TextLocale, draw_string, string_width,
    text_flags,
};

use super::{ConsoleEntry, ConsoleSeverity, DevConsole};

const BG_PANEL: [u8; 3] = [12, 14, 19];
const BG_HEADER: [u8; 3] = [20, 23, 30];
const BG_PROMPT: [u8; 3] = [24, 28, 36];
const BORDER_TINT: [u8; 3] = [146, 122, 76];
const DIVIDER_TINT: [u8; 3] = [84, 78, 64];
const CURSOR_TINT: [u8; 3] = [248, 214, 120];

const HEADER_H: i32 = 22;
const PROMPT_H: i32 = 24;
const PAD_X: i32 = 10;
const PAD_Y: i32 = 6;
const PROMPT_PREFIX: &str = "> ";

const fn rgb8(r: u8, g: u8, b: u8) -> RgbColor {
    [
        (r as u16) * 0x0101,
        (g as u16) * 0x0101,
        (b as u16) * 0x0101,
    ]
}

const TEXT_HEADER: RgbColor = rgb8(245, 212, 124);
const TEXT_HINT: RgbColor = rgb8(170, 166, 154);
const TEXT_INFO: RgbColor = rgb8(232, 226, 210);
const TEXT_ECHO: RgbColor = rgb8(216, 196, 142);
const TEXT_WARN: RgbColor = rgb8(246, 200, 108);
const TEXT_ERROR: RgbColor = rgb8(244, 134, 124);
const TEXT_SUCCESS: RgbColor = rgb8(168, 226, 152);
const TEXT_PROMPT: RgbColor = rgb8(248, 244, 230);

fn severity_color(severity: ConsoleSeverity) -> RgbColor {
    match severity {
        ConsoleSeverity::Info => TEXT_INFO,
        ConsoleSeverity::Echo => TEXT_ECHO,
        ConsoleSeverity::Warn => TEXT_WARN,
        ConsoleSeverity::Error => TEXT_ERROR,
        ConsoleSeverity::Success => TEXT_SUCCESS,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleLayout {
    pub panel_w: i32,
    pub panel_h: i32,
    pub header_h: i32,
    pub prompt_y: i32,
    pub prompt_h: i32,
    pub log_top: i32,
    pub log_bottom: i32,
    pub line_h: i32,
    pub visible_rows: usize,
}

impl ConsoleLayout {
    pub fn compute(viewport_w: i32, viewport_h: i32, font_pitch: i32) -> Self {
        let panel_w = viewport_w.max(1);
        let max_h = (viewport_h - 24).max(100).min(viewport_h.max(1));
        let min_h = 160.min(max_h);
        let panel_h = (viewport_h * 45 / 100).clamp(min_h, max_h);
        let header_h = HEADER_H.min(panel_h / 4);
        let prompt_h = PROMPT_H.min(panel_h / 4);
        let prompt_y = (panel_h - prompt_h - 2).max(header_h);
        let log_top = header_h + PAD_Y;
        let log_bottom = (prompt_y - PAD_Y).max(log_top);
        let line_h = font_pitch.clamp(14, 22);
        let visible_rows = ((log_bottom - log_top) / line_h).max(1) as usize;
        Self {
            panel_w,
            panel_h,
            header_h,
            prompt_y,
            prompt_h,
            log_top,
            log_bottom,
            line_h,
            visible_rows,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CachedKey {
    viewport: (i32, i32),
    revision: u64,
}

#[derive(Default)]
pub struct DevConsoleRenderer {
    white: Option<OverlayImage>,
    cached_key: Option<CachedKey>,
    text_image: Option<OverlayImage>,
    cursor_x: i32,
    layout: Option<ConsoleLayout>,
}

impl DevConsoleRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        renderer: &OverlayRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport_w: i32,
        viewport_h: i32,
        console: &DevConsole,
        font: Option<&FontFamily>,
        locale: Option<&TextLocale>,
    ) {
        if !console.is_open() {
            return;
        }
        if self.white.is_none() {
            self.white = Some(renderer.create_image(device, queue, 1, 1, &[0xff; 4]));
        }
        let pitch = font.map_or(16, |f| f.font(STYLE_PLAIN).line_pitch().max(14));
        let layout = ConsoleLayout::compute(viewport_w, viewport_h, pitch);
        self.layout = Some(layout);

        let key = CachedKey {
            viewport: (viewport_w, viewport_h),
            revision: console.revision(),
        };
        if self.cached_key == Some(key) {
            return;
        }

        let Some(font) = font else {
            self.text_image = None;
            self.cached_key = Some(key);
            self.cursor_x = PAD_X + 12;
            return;
        };

        let default_locale = TextLocale::from_stli_bytes(&[]);
        let locale = locale.unwrap_or(&default_locale);

        let (bmp, cursor_x) = rasterize_console(&layout, console, font, locale);
        let img = renderer.create_image(
            device,
            queue,
            bmp.width as u32,
            bmp.height as u32,
            &bitmap_to_rgba(&bmp),
        );
        self.text_image = Some(img);
        self.cursor_x = cursor_x;
        self.cached_key = Some(key);
    }

    pub fn draws<'a>(&'a self, console: &DevConsole, cursor_visible: bool) -> Vec<OverlayDraw<'a>> {
        if !console.is_open() {
            return Vec::new();
        }
        let (Some(white), Some(layout)) = (self.white.as_ref(), self.layout) else {
            return Vec::new();
        };

        let layer = OverlayLayer::Dialog;
        let mut draws = Vec::with_capacity(10);

        draws.push(OverlayDraw::fill(
            layer,
            white,
            [0, 0, layout.panel_w, layout.panel_h],
            BG_PANEL,
            228,
        ));
        draws.push(OverlayDraw::fill(
            layer,
            white,
            [0, 0, layout.panel_w, layout.header_h],
            BG_HEADER,
            238,
        ));
        draws.push(OverlayDraw::fill(
            layer,
            white,
            [0, layout.header_h, layout.panel_w, 1],
            DIVIDER_TINT,
            200,
        ));
        draws.push(OverlayDraw::fill(
            layer,
            white,
            [0, layout.prompt_y, layout.panel_w, layout.prompt_h],
            BG_PROMPT,
            240,
        ));
        draws.push(OverlayDraw::fill(
            layer,
            white,
            [0, layout.prompt_y, layout.panel_w, 1],
            DIVIDER_TINT,
            200,
        ));
        draws.push(OverlayDraw::fill(
            layer,
            white,
            [0, layout.panel_h - 2, layout.panel_w, 2],
            BORDER_TINT,
            235,
        ));

        if let Some(text_img) = self.text_image.as_ref() {
            draws.push(OverlayDraw::at(layer, text_img, 0, 0, 255));
        }

        if cursor_visible {
            let cx = self
                .cursor_x
                .clamp(PAD_X, (layout.panel_w - PAD_X - 2).max(PAD_X));
            let cy = layout.prompt_y + (layout.prompt_h - 14).max(2) / 2;
            draws.push(OverlayDraw::fill(
                layer,
                white,
                [cx, cy, 2, 14.min(layout.prompt_h - 2).max(4)],
                CURSOR_TINT,
                245,
            ));
        }

        draws
    }
}

fn rasterize_console(
    layout: &ConsoleLayout,
    console: &DevConsole,
    font: &FontFamily,
    locale: &TextLocale,
) -> (Bitmap32, i32) {
    let w = layout.panel_w.max(1);
    let h = layout.panel_h.max(1);
    let mut bmp = Bitmap32::new(w, h, 0);

    let left_mid = text_flags::MIDDLE | text_flags::SHADOW;
    let right_mid = text_flags::RIGHT | text_flags::MIDDLE | text_flags::SHADOW;
    let content_w = (w - PAD_X * 2).max(16);

    draw_line(
        &mut bmp,
        PAD_X,
        0,
        content_w,
        layout.header_h,
        "Mandrake Console",
        font,
        TEXT_HEADER,
        left_mid,
        locale,
    );

    let hint = if console.scroll_offset() > 0 {
        format!(
            "[scroll +{}]  F8 / Esc to close | Tab to complete",
            console.scroll_offset()
        )
    } else {
        "F8 / Esc to close | Tab to complete".to_owned()
    };
    if w >= 360 {
        draw_line(
            &mut bmp,
            PAD_X,
            0,
            content_w,
            layout.header_h,
            &hint,
            font,
            TEXT_HINT,
            right_mid,
            locale,
        );
    }

    let entries = console.visible_entries(layout.visible_rows);
    let start_y = layout.log_bottom - (entries.len() as i32 * layout.line_h);
    let base_y = start_y.max(layout.log_top);
    for (idx, entry) in entries.iter().enumerate() {
        let y = base_y + idx as i32 * layout.line_h;
        if y + layout.line_h > layout.log_bottom + 2 {
            break;
        }
        draw_entry(
            &mut bmp,
            PAD_X,
            y,
            content_w,
            layout.line_h,
            entry,
            font,
            left_mid,
            locale,
        );
    }

    let prompt_text = format!("{PROMPT_PREFIX}{}", console.input_text());
    let prompt_bytes = to_ascii_bytes(&prompt_text);
    draw_line_bytes(
        &mut bmp,
        PAD_X,
        layout.prompt_y,
        content_w,
        layout.prompt_h,
        &prompt_bytes,
        font,
        TEXT_PROMPT,
        left_mid,
        locale,
    );

    let cursor_byte = console.cursor_pos().min(console.input_text().len());
    let before_cursor = format!("{PROMPT_PREFIX}{}", &console.input_text()[..cursor_byte]);
    let cursor_w = string_width(font, STYLE_PLAIN, &to_ascii_bytes(&before_cursor), locale);
    let cursor_x = PAD_X + cursor_w + 1;

    (bmp, cursor_x)
}

#[allow(clippy::too_many_arguments)]
fn draw_entry(
    bmp: &mut Bitmap32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    entry: &ConsoleEntry,
    font: &FontFamily,
    flags: u32,
    locale: &TextLocale,
) {
    let bytes = to_ascii_bytes(&entry.text);
    draw_line_bytes(
        bmp,
        x,
        y,
        w,
        h,
        &bytes,
        font,
        severity_color(entry.severity),
        flags,
        locale,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_line(
    bmp: &mut Bitmap32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    text: &str,
    font: &FontFamily,
    color: RgbColor,
    flags: u32,
    locale: &TextLocale,
) {
    let bytes = to_ascii_bytes(text);
    draw_line_bytes(bmp, x, y, w, h, &bytes, font, color, flags, locale);
}

#[allow(clippy::too_many_arguments)]
fn draw_line_bytes(
    bmp: &mut Bitmap32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    bytes: &[u8],
    font: &FontFamily,
    color: RgbColor,
    flags: u32,
    locale: &TextLocale,
) {
    let rect = Rect::new(y, x, y + h, x + w);
    draw_string(
        bmp,
        rect,
        TextClip::SameAsRect,
        font,
        STYLE_PLAIN,
        bytes,
        color,
        flags,
        0,
        locale,
    );
}

fn to_ascii_bytes(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        // Myth's font renderer treats '|' as an inline style/colour escape; double it for a literal pipe.
        if ch == '|' {
            out.push(b'|');
            out.push(b'|');
        } else if ch.is_ascii() && !ch.is_ascii_control() {
            out.push(ch as u8);
        } else if ch == '—' || ch == '–' {
            out.push(b'-');
        } else {
            out.push(b'?');
        }
    }
    out
}

fn bitmap_to_rgba(bmp: &Bitmap32) -> Vec<u8> {
    bmp.pixels
        .iter()
        .flat_map(|&p| [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8])
        .collect()
}
