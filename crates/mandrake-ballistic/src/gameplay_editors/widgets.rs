use std::ops::{BitAnd, BitAndAssign, BitOrAssign, Not};

use egui::{Color32, CornerRadius, Margin, RichText, Sense, Stroke, Vec2};

use super::DAMAGE_TYPE_OPTIONS;
use crate::tag_editors::{rgb16_hex_string, rgb16_to_color32, rgb16_to_srgb, srgb_to_rgb16};
use crate::theme::BallisticPalette;

pub(super) fn section_card(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: Option<&str>,
    body: impl FnOnce(&mut egui::Ui),
) {
    let palette = BallisticPalette::for_ui(ui);
    let inner_w = (ui.available_width() - 28.0).max(240.0);
    egui::Frame::new()
        .fill(palette.card_bg)
        .stroke(Stroke::new(1.0, palette.card_border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.label(RichText::new(title).strong().color(palette.heading_text));
            if let Some(sub) = subtitle {
                ui.add(
                    egui::Label::new(RichText::new(sub).small().color(palette.muted_text)).wrap(),
                );
            }
            ui.add_space(6.0);
            body(ui);
        });
    ui.add_space(8.0);
}

pub(super) fn warn_banner(ui: &mut egui::Ui, message: &str) {
    let palette = BallisticPalette::for_ui(ui);
    let inner_w = (ui.available_width() - 24.0).max(240.0);
    egui::Frame::new()
        .fill(palette.warn_banner_bg)
        .stroke(Stroke::new(1.0, palette.warn_banner_border))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.add(
                egui::Label::new(
                    RichText::new(message)
                        .small()
                        .strong()
                        .color(palette.warn_banner_text),
                )
                .wrap(),
            );
        });
    ui.add_space(6.0);
}

pub(super) fn status_pill(ui: &mut egui::Ui, text: &str, fill: Color32, fg: Color32) {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().strong().color(fg));
        });
}

pub(super) fn draw_color_swatch(ui: &mut egui::Ui, color: Color32, size: Vec2) {
    let palette = BallisticPalette::for_ui(ui);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(4),
        color,
        Stroke::new(1.0, palette.card_border),
        egui::StrokeKind::Inside,
    );
}

pub(super) trait BitFlagsValue:
    egui::emath::Numeric
    + Copy
    + PartialEq
    + BitAnd<Output = Self>
    + BitOrAssign
    + BitAndAssign
    + Not<Output = Self>
{
    const HEX_DIGITS: usize;
    const ZERO: Self;
}

impl BitFlagsValue for u32 {
    const HEX_DIGITS: usize = 8;
    const ZERO: Self = 0;
}

impl BitFlagsValue for u16 {
    const HEX_DIGITS: usize = 4;
    const ZERO: Self = 0;
}

pub(super) fn render_hex_flag_field<T: BitFlagsValue>(
    ui: &mut egui::Ui,
    value: &mut T,
    read_only: bool,
) {
    ui.add_enabled(
        !read_only,
        egui::DragValue::new(value)
            .hexadecimal(T::HEX_DIGITS, false, false)
            .prefix("0x"),
    );
}

pub(super) fn render_flag_bits<T: BitFlagsValue>(
    ui: &mut egui::Ui,
    flags: &mut T,
    defs: &[(T, &str)],
    read_only: bool,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Raw Flags");
        render_hex_flag_field(ui, flags, read_only);
    });
    if !defs.is_empty() {
        ui.add_space(4.0);
        ui.add_enabled_ui(!read_only, |ui| {
            ui.horizontal_wrapped(|ui| {
                for &(bit, label) in defs {
                    let mut active = (*flags & bit) != T::ZERO;
                    if ui.checkbox(&mut active, label).changed() {
                        if active {
                            *flags |= bit;
                        } else {
                            *flags &= !bit;
                        }
                    }
                }
            });
        });
    }
}

pub(super) fn render_rgb16_color_row(
    ui: &mut egui::Ui,
    label: &str,
    color: &mut [u16; 3],
    read_only: bool,
) {
    let palette = BallisticPalette::for_ui(ui);
    ui.label(RichText::new(label).color(palette.secondary_text));
    ui.horizontal_wrapped(|ui| {
        draw_color_swatch(ui, rgb16_to_color32(*color), Vec2::new(42.0, 20.0));
        ui.add_enabled_ui(!read_only, |ui| {
            let mut srgb = rgb16_to_srgb(*color);
            if ui.color_edit_button_srgb(&mut srgb).changed() {
                *color = srgb_to_rgb16(srgb);
            }
            ui.label(RichText::new("R").small().color(palette.muted_text));
            ui.add(egui::DragValue::new(&mut color[0]).speed(256.0));
            ui.label(RichText::new("G").small().color(palette.muted_text));
            ui.add(egui::DragValue::new(&mut color[1]).speed(256.0));
            ui.label(RichText::new("B").small().color(palette.muted_text));
            ui.add(egui::DragValue::new(&mut color[2]).speed(256.0));
            if ui.small_button("Clear").clicked() {
                *color = [0, 0, 0];
            }
        });
        ui.label(
            RichText::new(rgb16_hex_string(*color))
                .small()
                .monospace()
                .color(palette.muted_text),
        );
    });
}

pub(super) fn damage_type_label(ty: i16) -> String {
    DAMAGE_TYPE_OPTIONS
        .iter()
        .find(|&&(id, _)| id == ty)
        .map_or_else(|| format!("Custom ({ty})"), |&(_, name)| name.to_owned())
}
