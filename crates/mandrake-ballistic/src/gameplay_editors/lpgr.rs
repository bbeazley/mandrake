use std::ops::{Deref, DerefMut};

use anyhow::Result;
use mandrake_common::FourCC;
use mandrake_tag::m3::M3EditableLpgrTag;

use super::EditableTagBuffer;
use super::widgets::{render_hex_flag_field, section_card};
use crate::catalog::{TagCatalog, TagKey};
use crate::mesh_header_editor::render_tag_picker;
use crate::project::PluginProject;
use crate::tag_editors::{TagEditorAction, impl_buffered_editor_deref};

pub struct LpgrEditorState {
    pub buf: EditableTagBuffer<M3EditableLpgrTag>,
}

impl_buffered_editor_deref!(LpgrEditorState => M3EditableLpgrTag);

impl LpgrEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            buf: EditableTagBuffer::new(M3EditableLpgrTag::from_bytes(data)?),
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
        self.buf.render_bar(ui, read_only, actions, |lpgr| {
            Ok((lpgr.to_bytes(), format!("Saved lpgr {key}")))
        });

        let before = self.buf.value.clone();
        let epoch = self.buf.edit_epoch;

        section_card(
            ui,
            "Flags & References",
            Some("Sprite visual, particle physics, chained LPGR, and local light"),
            |ui| {
                egui::Grid::new(("lpgr_refs", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Flags");
                        render_hex_flag_field(ui, &mut self.buf.value.flags, read_only);
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("lpgr_spri_{}_{epoch}", key.id),
                            "Sprite (spri / .256)",
                            &mut self.buf.value.sprite_tag,
                            &[FourCC(*b"spri"), FourCC(*b".256")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("lpgr_phys_{}_{epoch}", key.id),
                            "Physics (phys)",
                            &mut self.buf.value.physics_tag,
                            &[FourCC(*b"phys")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("lpgr_next_{}_{epoch}", key.id),
                            "Next Chained LPGR (lpgr)",
                            &mut self.buf.value.next_lpgr_tag,
                            &[FourCC(*b"lpgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("lpgr_loli_{}_{epoch}", key.id),
                            "Local Light (loli)",
                            &mut self.buf.value.local_light_tag,
                            &[FourCC(*b"loli")],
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
            "Scale, Count, Radius & Timing (Base ± Delta)",
            Some("Particle emitter distribution, duration, fade envelope, and delay"),
            |ui| {
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("lpgr_params", key.id.0))
                        .num_columns(4)
                        .spacing([14.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Scale Base");
                            ui.add(egui::DragValue::new(&mut self.buf.value.scale_base));
                            ui.label("Scale Delta");
                            ui.add(egui::DragValue::new(&mut self.buf.value.scale_delta));
                            ui.end_row();

                            ui.label("Target Count Base");
                            ui.add(egui::DragValue::new(&mut self.buf.value.target_count_base));
                            ui.label("Target Count Delta");
                            ui.add(egui::DragValue::new(&mut self.buf.value.target_count_delta));
                            ui.end_row();

                            ui.label("Initial Radius Base");
                            ui.add(egui::DragValue::new(
                                &mut self.buf.value.initial_radius_base,
                            ));
                            ui.label("Initial Radius Delta");
                            ui.add(egui::DragValue::new(
                                &mut self.buf.value.initial_radius_delta,
                            ));
                            ui.end_row();

                            ui.label("Lifespan Base");
                            ui.add(egui::DragValue::new(&mut self.buf.value.lifespan_base));
                            ui.label("Lifespan Delta");
                            ui.add(egui::DragValue::new(&mut self.buf.value.lifespan_delta));
                            ui.end_row();

                            ui.label("Duration Base");
                            ui.add(egui::DragValue::new(&mut self.buf.value.duration_base));
                            ui.label("Duration Delta");
                            ui.add(egui::DragValue::new(&mut self.buf.value.duration_delta));
                            ui.end_row();

                            ui.label("Fade In Base");
                            ui.add(egui::DragValue::new(&mut self.buf.value.fade_in_base));
                            ui.label("Fade In Delta");
                            ui.add(egui::DragValue::new(&mut self.buf.value.fade_in_delta));
                            ui.end_row();

                            ui.label("Fade Out Base");
                            ui.add(egui::DragValue::new(&mut self.buf.value.fade_out_base));
                            ui.label("Fade Out Delta");
                            ui.add(egui::DragValue::new(&mut self.buf.value.fade_out_delta));
                            ui.end_row();

                            ui.label("Delay Base");
                            ui.add(egui::DragValue::new(&mut self.buf.value.delay_base));
                            ui.label("Delay Delta");
                            ui.add(egui::DragValue::new(&mut self.buf.value.delay_delta));
                            ui.end_row();
                        });
                });
            },
        );

        section_card(
            ui,
            "Vertical Motion (Z Axis)",
            Some("Spawn altitude offset, initial vertical velocity, and vertical acceleration"),
            |ui| {
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("lpgr_z", key.id.0))
                        .num_columns(6)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Z Offset");
                            ui.add(egui::DragValue::new(&mut self.buf.value.z_offset));
                            ui.label("Z Velocity");
                            ui.add(egui::DragValue::new(&mut self.buf.value.z_vel));
                            ui.label("Z Accel");
                            ui.add(egui::DragValue::new(&mut self.buf.value.z_accel));
                            ui.end_row();
                        });
                });
            },
        );

        self.buf.record_with_ui(ui.ctx(), before);
    }
}
