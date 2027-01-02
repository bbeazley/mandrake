use mandrake_tag::Rect;
use mandrake_tag::font::{self, Bitmap32, RgbColor, TextClip, text_flags};
use mandrake_view::interface_bitmap::{blend_level, palette_pixel};

use super::scrollbar::BAR_WIDTH;
use super::{Kind, List, ListPayload, Row, lf};
use crate::controls::{DrawContext, ItemState, game_list, lobby_rows, mpll};

const ORDER_COLORS: [RgbColor; 7] = [
    [0, 0, 0],
    [17664, 38144, 58624],
    [44288, 3584, 58880],
    [54528, 16384, 25856],
    [16384, 54528, 20480],
    [49152, 54528, 16384],
    [54528, 34048, 16384],
];

pub(in crate::controls) fn fill_rect(
    bitmap: &mut Bitmap32,
    color: RgbColor,
    rect: Rect,
    transparency: u32,
) {
    let [r, g, b] = color.map(|v| (v >> 8) as u8);
    let c = palette_pixel([r, g, b, 0xff]);
    let level = transparency >> 12 & 0xf;
    for y in rect.top.max(0)..rect.bottom.min(bitmap.height) {
        for x in rect.left.max(0)..rect.right.min(bitmap.width) {
            let v = if level == 0 {
                c
            } else {
                blend_level(bitmap.get(x, y), c, level)
            };
            bitmap.set(x, y, v);
        }
    }
}

pub(in crate::controls) fn frame_rect(
    bitmap: &mut Bitmap32,
    color: RgbColor,
    rect: Rect,
    transparency: u32,
) {
    let (t, l, b, r) = (rect.top, rect.left, rect.bottom - 1, rect.right - 1);
    let one = |top, left, bottom, right| Rect::new(top, left, bottom, right);
    fill_rect(bitmap, color, one(t, l, t + 1, r + 1), transparency);
    fill_rect(bitmap, color, one(t, r, b + 1, r + 1), transparency);
    fill_rect(bitmap, color, one(b, l, b + 1, r + 1), transparency);
    fill_rect(bitmap, color, one(t, l, b + 1, l + 1), transparency);
}

pub(in crate::controls) const fn inset(r: Rect, across: i32, down: i32) -> Rect {
    Rect::new(
        r.top + down,
        r.left + across,
        r.bottom - down,
        r.right - across,
    )
}

impl List {
    pub(super) fn draw_list(&self, item: &ItemState, ctx: &DrawContext<'_>, bitmap: &mut Bitmap32) {
        let b = self.bounds;
        if self.flags & lf::FRAME != 0 {
            frame_rect(bitmap, [0; 3], b, 0x8000);
            fill_rect(bitmap, [0; 3], inset(b, 1, 1), 0x5555);
        }
        if self.has_bar() {
            self.draw_bar(bitmap, self.flags & lf::SCROLLABLE != 0);
        }
        let view = self.view_height();
        let scroll = if self.kind == Kind::Chat && self.content_end() < view {
            self.content_end() - view
        } else {
            self.scroll()
        };
        let right_cut = if self.has_bar() { BAR_WIDTH } else { 0 };
        for row in self.rows.iter().filter(|r| r.visible) {
            if row.top + row.height <= scroll || row.top >= scroll + view {
                continue;
            }
            let (across, down) = self.gutters;
            let top = b.top + down + row.top - scroll;
            let rect = Rect::new(
                top,
                b.left + across,
                top + row.height,
                b.right - across - right_cut,
            );
            let clip = Rect::new(
                top.max(b.top + down),
                rect.left,
                (top + row.height).min(b.top + down + view),
                rect.right,
            );
            self.draw_row(row, rect, clip, row.enabled && item.enabled(), ctx, bitmap);
        }
        if ctx.focused && self.flags & lf::FOCUS_RING != 0 {
            let ring = inset(b, -4, -4);
            frame_rect(bitmap, self.colors[9], ring, 0x8000);
            frame_rect(bitmap, self.colors[9], inset(ring, 1, 1), 0);
        }
    }

    fn draw_row(
        &self,
        row: &Row,
        rect: Rect,
        clip: Rect,
        enabled: bool,
        ctx: &DrawContext<'_>,
        bitmap: &mut Bitmap32,
    ) {
        let Some(family) = &self.family else { return };
        let c = &self.colors;
        let has_game_rows =
            matches!(&self.payload, ListPayload::Games { rows, .. } if !rows.is_empty());
        if row.selected && (self.kind != Kind::Games || !has_game_rows) {
            let area = Rect::new(
                rect.top.max(clip.top),
                rect.left.max(clip.left),
                rect.bottom.min(clip.bottom),
                rect.right.min(clip.right),
            );
            fill_rect(bitmap, c[6], area, 0x4000);
        }
        let shadow = if row.selected || self.no_shadow {
            0
        } else {
            text_flags::SHADOW
        };
        let plain_color = |selected: bool, enabled: bool| {
            if selected {
                c[7]
            } else if enabled {
                c[3]
            } else {
                c[4]
            }
        };
        let (color, flags) = match (self.kind, &self.payload) {
            (Kind::Plain, _) => return,
            (
                Kind::Players | Kind::Buddies | Kind::Order,
                ListPayload::Players { rows, nepi, .. },
            ) if !rows.is_empty() => {
                let art = lobby_rows::RowArt {
                    family,
                    locale: ctx.res.locale(),
                    nepi: nepi.as_ref(),
                    name_padding: self.player_name_padding,
                };
                if let Some(p) = rows.iter().find(|p| p.id == row.value) {
                    lobby_rows::draw_player(p, rect, clip, enabled, &art, bitmap);
                }
                return;
            }
            (Kind::Players | Kind::Buddies | Kind::Order, _) => {
                (plain_color(row.selected, enabled), 0)
            }
            (Kind::Chat, ListPayload::Chat { rows, base }) => {
                let art = lobby_rows::RowArt {
                    family,
                    locale: ctx.res.locale(),
                    nepi: None,
                    name_padding: self.player_name_padding,
                };
                let index = usize::try_from(row.value).unwrap_or(usize::MAX);
                if let Some(chat_row) = index.checked_sub(*base).and_then(|i| rows.get(i)) {
                    lobby_rows::draw_chat(chat_row, rect, clip, &art, bitmap);
                }
                return;
            }
            (Kind::Chat, _) => return,
            (Kind::Games, ListPayload::Games { rows, negi, .. }) if !rows.is_empty() => {
                let art = game_list::GameRowArt {
                    family,
                    locale: ctx.res.locale(),
                    negi: negi.as_ref(),
                };
                if let Some(g) = rows.iter().find(|g| g.game_id as i32 == row.value) {
                    game_list::draw_game(g, rect, clip, row.selected, enabled, &art, bitmap);
                }
                return;
            }
            (Kind::Games, _) => (plain_color(row.selected, enabled), 0),
            (Kind::MissingPlugins, ListPayload::MissingPlugins { rows, sba, .. }) => {
                let art = mpll::RowArt {
                    family,
                    locale: ctx.res.locale(),
                    sba: sba.as_ref(),
                    baie: self.baie.as_ref(),
                    colors: &self.colors,
                };
                let index = usize::try_from(row.value).unwrap_or(usize::MAX);
                if let Some(m) = rows.get(index) {
                    mpll::draw_row(m, rect, clip, row.selected, enabled, &art, bitmap);
                }
                return;
            }
            (Kind::MissingPlugins, _) => return,
            (Kind::Carnage, ListPayload::Carnage(Some(rows))) => {
                let index = usize::try_from(row.value).unwrap_or(usize::MAX);
                rows.draw_row(index, rect, clip, family, ctx.res.locale(), bitmap);
                return;
            }
            (Kind::Carnage, _) => return,
            (Kind::Tags, _) => (plain_color(row.selected, enabled), 0),
            (Kind::Entries, _) => {
                let color = if row.selected {
                    c[7]
                } else if !row.look.listed {
                    c[5]
                } else if (100..700).contains(&row.look.order) {
                    ORDER_COLORS[(row.look.order / 100) as usize]
                } else {
                    c[3]
                };
                let color = if enabled {
                    color
                } else {
                    color.map(|v| ((u32::from(v) * 0xaaaa) >> 16) as u16)
                };
                (color, shadow)
            }
            (Kind::Plugins, _) => {
                let color = if !enabled {
                    c[4]
                } else if row.selected {
                    c[7]
                } else {
                    c[3]
                };
                (color, shadow)
            }
            (Kind::Strings, _) => {
                let color = plain_color(row.selected, enabled);
                let flags = if self.flags & lf::ROW_STYLE != 0 {
                    text_flags::WRAP
                } else {
                    shadow
                };
                (color, flags)
            }
        };
        font::draw_string(
            bitmap,
            rect,
            TextClip::Rect(clip),
            family,
            font::STYLE_PLAIN,
            &row.text,
            color,
            flags,
            0,
            ctx.res.locale(),
        );
    }
}
