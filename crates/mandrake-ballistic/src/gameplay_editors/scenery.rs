use std::ops::{Deref, DerefMut};

use anyhow::Result;
use mandrake_common::FourCC;
use mandrake_tag::m3::M3EditableSceneryTag;
use mandrake_tag::scenery::SceneryTag;

use super::EditableTagBuffer;
use super::widgets::{render_flag_bits, section_card};
use crate::catalog::{TagCatalog, TagKey};
use crate::mesh_header_editor::render_tag_picker;
use crate::project::PluginProject;
use crate::tag_editors::{TagEditorAction, impl_buffered_editor_deref};

const SCENERY_FLAG_DEFS: &[(u32, &str)] = &[(
    SceneryTag::FLAG_MARKS_CELLS_IMPASSABLE,
    "Marks Cells Impassable",
)];

const SCENERY_SKMD_LABELS: [&str; M3EditableSceneryTag::SKMD_COUNT] = [
    "Intact Model (skmd)",
    "Destroyed Model (skmd)",
    "Extra Model (skmd)",
];

const SCENERY_PRGR_LABELS: [&str; M3EditableSceneryTag::PRGR_COUNT] = [
    "Impact Group (prgr)",
    "Destroyed Group (prgr)",
    "Extra Group 3 (prgr)",
    "Extra Group 4 (prgr)",
];

pub struct SceneryEditorState {
    pub buf: EditableTagBuffer<M3EditableSceneryTag>,
}

impl_buffered_editor_deref!(SceneryEditorState => M3EditableSceneryTag);

impl SceneryEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            buf: EditableTagBuffer::new(M3EditableSceneryTag::from_bytes(data)?),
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
        self.buf.render_bar(ui, read_only, actions, |scenery| {
            Ok((scenery.to_bytes(), format!("Saved scen {key}")))
        });

        let before = self.buf.value.clone();
        let epoch = self.buf.edit_epoch;

        section_card(
            ui,
            "Flags & Animation Sequences",
            Some("Passability behavior and intact/destroyed sequence indices (-1 = unset)"),
            |ui| {
                render_flag_bits(ui, &mut self.buf.value.flags, SCENERY_FLAG_DEFS, read_only);
                ui.add_space(6.0);
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("scen_seq", key.id.0))
                        .num_columns(4)
                        .spacing([14.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Intact Sequence");
                            ui.add(egui::DragValue::new(&mut self.buf.value.sequence_index));
                            ui.label("Destroyed Sequence");
                            ui.add(egui::DragValue::new(
                                &mut self.buf.value.destroyed_sequence_index,
                            ));
                            ui.end_row();
                        });
                });
            },
        );

        section_card(
            ui,
            "Skeletal Models (3x skmd)",
            Some("Intact, destroyed, and extra scenery models"),
            |ui| {
                egui::Grid::new(("scen_skmd", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        for (i, skmd) in self.buf.value.skmd_tags.iter_mut().enumerate() {
                            render_tag_picker(
                                ui,
                                &format!("scen_skmd_{}_{i}_{epoch}", key.id),
                                SCENERY_SKMD_LABELS[i],
                                skmd,
                                &[FourCC(*b"skmd")],
                                project,
                                catalog,
                                read_only,
                            );
                            ui.end_row();
                        }
                    });
            },
        );

        section_card(
            ui,
            "Object Physics, Projectile & Audio / Collection",
            Some("Collision object, triggered projectile, and sound or collection reference"),
            |ui| {
                egui::Grid::new(("scen_refs", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        render_tag_picker(
                            ui,
                            &format!("scen_core_{}_{epoch}", key.id),
                            "Sound / Collection Ref (soun / core / .256)",
                            &mut self.buf.value.sound_or_core_tag,
                            &[FourCC(*b"soun"), FourCC(*b"core"), FourCC(*b".256")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("scen_obje_{}_{epoch}", key.id),
                            "Object Physics (obje)",
                            &mut self.buf.value.object_tag,
                            &[FourCC(*b"obje")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("scen_proj_{}_{epoch}", key.id),
                            "Projectile (proj)",
                            &mut self.buf.value.projectile_tag,
                            &[FourCC(*b"proj")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();
                    });
            },
        );

        section_card(
            ui,
            "Projectile Groups (4x prgr)",
            Some("Debris and effects spawned on impact or destruction"),
            |ui| {
                egui::Grid::new(("scen_prgr", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        for (i, prgr) in self.buf.value.prgr_tags.iter_mut().enumerate() {
                            render_tag_picker(
                                ui,
                                &format!("scen_prgr_{}_{i}_{epoch}", key.id),
                                SCENERY_PRGR_LABELS[i],
                                prgr,
                                &[FourCC(*b"prgr")],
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
