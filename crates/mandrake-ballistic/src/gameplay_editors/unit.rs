use std::ops::{Deref, DerefMut};

use anyhow::Result;
use egui::{RichText, Vec2};
use mandrake_common::FourCC;
use mandrake_tag::m3::M3EditableUnitTag;

use super::EditableTagBuffer;
use super::widgets::{
    draw_color_swatch, render_hex_flag_field, render_rgb16_color_row, section_card, warn_banner,
};
use crate::catalog::{TagCatalog, TagKey};
use crate::mesh_header_editor::render_tag_picker;
use crate::project::PluginProject;
use crate::tag_editors::{
    TagEditorAction, impl_buffered_editor_deref, rgb16_hex_string, rgb16_to_color32,
};
use crate::theme::BallisticPalette;

const UNIT_TXST_LABELS: [&str; M3EditableUnitTag::TXST_SLOT_COUNT] = [
    "Portrait / Slot 0 (txst)",
    "Variant Slot 1 (txst)",
    "Variant Slot 2 (txst)",
    "Variant Slot 3 (txst)",
];

pub struct UnitEditorState {
    pub buf: EditableTagBuffer<M3EditableUnitTag>,
}

impl_buffered_editor_deref!(UnitEditorState => M3EditableUnitTag);

impl UnitEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            buf: EditableTagBuffer::new(M3EditableUnitTag::from_bytes(data)?),
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.buf.value.to_bytes()
    }

    pub fn to_bytes_result(&self) -> Result<Vec<u8>> {
        Ok(self.to_bytes())
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        key: TagKey,
        project: &PluginProject,
        catalog: Option<&TagCatalog>,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
    ) {
        self.buf.render_bar(ui, read_only, actions, |unit| {
            Ok((unit.to_bytes(), format!("Saved unit {key}")))
        });

        let before = self.buf.value.clone();
        let epoch = self.buf.edit_epoch;

        if self.buf.value.monster_tag.is_none() {
            warn_banner(
                ui,
                "Monster reference (mons) is unset — placed markers of this unit will not resolve a model or stats.",
            );
        }

        section_card(
            ui,
            "Unit Identity & Flags",
            Some("Links this unit archetype to its Monster definition"),
            |ui| {
                egui::Grid::new(("unit_core", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        render_tag_picker(
                            ui,
                            &format!("unit_mons_{}_{epoch}", key.id),
                            "Monster Definition (mons)",
                            &mut self.buf.value.monster_tag,
                            &[FourCC(*b"mons")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        ui.label("Flags");
                        render_hex_flag_field(ui, &mut self.buf.value.flags, read_only);
                        ui.end_row();
                    });
            },
        );

        section_card(
            ui,
            "Team & Armor Colors (RGB16)",
            Some("Live preview of primary and secondary tint channels"),
            |ui| {
                let palette = BallisticPalette::for_ui(ui);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Combined Preview")
                            .small()
                            .color(palette.muted_text),
                    );
                    draw_color_swatch(
                        ui,
                        rgb16_to_color32(self.buf.value.primary_color),
                        Vec2::new(64.0, 22.0),
                    );
                    draw_color_swatch(
                        ui,
                        rgb16_to_color32(self.buf.value.secondary_color),
                        Vec2::new(64.0, 22.0),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Primary {}  /  Secondary {}",
                            rgb16_hex_string(self.buf.value.primary_color),
                            rgb16_hex_string(self.buf.value.secondary_color)
                        ))
                        .small()
                        .monospace()
                        .color(palette.secondary_text),
                    );
                });
                ui.add_space(6.0);
                egui::Grid::new(("unit_colors", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        render_rgb16_color_row(
                            ui,
                            "Primary Color",
                            &mut self.buf.value.primary_color,
                            read_only,
                        );
                        ui.end_row();
                        render_rgb16_color_row(
                            ui,
                            "Secondary Color",
                            &mut self.buf.value.secondary_color,
                            read_only,
                        );
                        ui.end_row();
                    });
            },
        );

        section_card(
            ui,
            "Texture Stack Slots (4x txst)",
            Some("Portrait and skin variant overrides"),
            |ui| {
                egui::Grid::new(("unit_txst", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        for (i, slot) in self.buf.value.txst_slots.iter_mut().enumerate() {
                            render_tag_picker(
                                ui,
                                &format!("unit_txst_{}_{i}_{epoch}", key.id),
                                UNIT_TXST_LABELS[i],
                                slot,
                                &[FourCC(*b"txst")],
                                project,
                                catalog,
                                read_only,
                            );
                            ui.end_row();
                        }
                    });
            },
        );

        self.buf.record_with_ui(ui.ctx(), before);
    }
}
