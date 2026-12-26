use std::ops::{Deref, DerefMut};

use anyhow::Result;
use egui::{CornerRadius, Margin, RichText, Stroke};
use mandrake_common::FourCC;
use mandrake_tag::m3::{M3EditableProjectileGroupPart, M3EditableProjectileGroupTag};

use super::EditableTagBuffer;
use super::widgets::{render_hex_flag_field, section_card, status_pill};
use crate::catalog::{TagCatalog, TagKey};
use crate::mesh_header_editor::render_tag_picker;
use crate::project::PluginProject;
use crate::tag_editors::{TagEditorAction, impl_buffered_editor_deref};
use crate::theme::BallisticPalette;

pub struct ProjectileGroupEditorState {
    pub buf: EditableTagBuffer<M3EditableProjectileGroupTag>,
}

impl_buffered_editor_deref!(ProjectileGroupEditorState => M3EditableProjectileGroupTag);

impl ProjectileGroupEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            buf: EditableTagBuffer::new(M3EditableProjectileGroupTag::from_bytes(data)?),
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.buf.value.to_bytes()
    }

    pub fn to_bytes_result(&self) -> Result<Vec<u8>> {
        Ok(self.to_bytes())
    }

    pub fn add_part(&mut self) -> bool {
        if self.buf.value.parts.len() >= M3EditableProjectileGroupTag::MAX_PARTS {
            return false;
        }
        self.buf
            .apply_edit(|g| g.parts.push(M3EditableProjectileGroupPart::default()));
        self.buf.edit_epoch = self.buf.edit_epoch.wrapping_add(1);
        true
    }

    pub fn duplicate_part(&mut self, index: usize) -> bool {
        if index >= self.buf.value.parts.len()
            || self.buf.value.parts.len() >= M3EditableProjectileGroupTag::MAX_PARTS
        {
            return false;
        }
        self.buf.apply_edit(|g| {
            let copy = g.parts[index].clone();
            g.parts.insert(index + 1, copy);
        });
        self.buf.edit_epoch = self.buf.edit_epoch.wrapping_add(1);
        true
    }

    pub fn remove_part(&mut self, index: usize) -> bool {
        if index >= self.buf.value.parts.len() {
            return false;
        }
        self.buf.apply_edit(|g| {
            g.parts.remove(index);
        });
        self.buf.edit_epoch = self.buf.edit_epoch.wrapping_add(1);
        true
    }

    pub fn move_part_up(&mut self, index: usize) -> bool {
        if index == 0 || index >= self.buf.value.parts.len() {
            return false;
        }
        self.buf.apply_edit(|g| g.parts.swap(index, index - 1));
        self.buf.edit_epoch = self.buf.edit_epoch.wrapping_add(1);
        true
    }

    pub fn move_part_down(&mut self, index: usize) -> bool {
        if index + 1 >= self.buf.value.parts.len() {
            return false;
        }
        self.buf.apply_edit(|g| g.parts.swap(index, index + 1));
        self.buf.edit_epoch = self.buf.edit_epoch.wrapping_add(1);
        true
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
        self.buf.render_bar(ui, read_only, actions, |group| {
            Ok((group.to_bytes(), format!("Saved prgr {key}")))
        });

        let before = self.buf.value.clone();
        let epoch = self.buf.edit_epoch;
        let palette = BallisticPalette::for_ui(ui);

        section_card(
            ui,
            "Group Flags & Linked Effects",
            Some("Triggered mesh effect, sound, and local projectile group"),
            |ui| {
                egui::Grid::new(("prgr_hdr", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Flags");
                        render_hex_flag_field(ui, &mut self.buf.value.flags, read_only);
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("prgr_meef_{}_{epoch}", key.id),
                            "Mesh Effect (meef)",
                            &mut self.buf.value.mesh_effect,
                            &[FourCC(*b"meef")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("prgr_soun_{}_{epoch}", key.id),
                            "Sound (soun)",
                            &mut self.buf.value.sound,
                            &[FourCC(*b"soun")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("prgr_lpgr_{}_{epoch}", key.id),
                            "Local Group (lpgr)",
                            &mut self.buf.value.local_group,
                            &[FourCC(*b"lpgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();
                    });
            },
        );

        enum PartListOp {
            Add,
            Duplicate(usize),
            Delete(usize),
            MoveUp(usize),
            MoveDown(usize),
        }
        let mut pending_op: Option<PartListOp> = None;

        let part_count = self.buf.value.parts.len();
        let can_add = !read_only && part_count < M3EditableProjectileGroupTag::MAX_PARTS;
        section_card(
            ui,
            &format!(
                "Projectile Parts ({part_count} / {})",
                M3EditableProjectileGroupTag::MAX_PARTS
            ),
            Some("Add, duplicate, delete, or reorder up to 15 spawned projectile parts"),
            |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            can_add,
                            egui::Button::new(RichText::new("+ Add Part").color(if can_add {
                                palette.primary_btn_text
                            } else {
                                palette.muted_text
                            }))
                            .fill(if can_add {
                                palette.primary_btn_bg
                            } else {
                                palette.meta_badge_bg
                            }),
                        )
                        .clicked()
                    {
                        pending_op = Some(PartListOp::Add);
                    }
                    if part_count >= M3EditableProjectileGroupTag::MAX_PARTS {
                        ui.label(
                            RichText::new("Maximum 15 parts reached")
                                .small()
                                .color(palette.status_warn_text),
                        );
                    }
                });
                ui.add_space(6.0);

                if self.buf.value.parts.is_empty() {
                    ui.label(
                        RichText::new("No parts configured. Click '+ Add Part' to add one.")
                            .color(palette.muted_text),
                    );
                }

                for (idx, part) in self.buf.value.parts.iter_mut().enumerate() {
                    let sub_w = (ui.available_width() - 28.0).max(220.0);
                    egui::Frame::new()
                        .fill(palette.panel_bg)
                        .stroke(Stroke::new(1.0, palette.panel_border))
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(sub_w);
                            ui.set_max_width(sub_w);
                            ui.horizontal(|ui| {
                                let proj_lbl = part
                                    .projectile_tag
                                    .map_or_else(|| "(none)".to_owned(), |id| id.to_string());
                                ui.label(
                                    RichText::new(format!("Part #{idx}"))
                                        .strong()
                                        .color(palette.heading_text),
                                );
                                status_pill(
                                    ui,
                                    &format!("proj: {proj_lbl}"),
                                    palette.meta_badge_bg,
                                    palette.meta_badge_text,
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "count {} ± {}",
                                        part.count_min, part.count_delta
                                    ))
                                    .small()
                                    .color(palette.secondary_text),
                                );

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.add_space(4.0);
                                        if ui
                                            .add_enabled(
                                                !read_only,
                                                egui::Button::new(
                                                    RichText::new("Delete")
                                                        .small()
                                                        .color(palette.danger_btn_text),
                                                )
                                                .fill(palette.danger_btn_bg),
                                            )
                                            .clicked()
                                        {
                                            pending_op = Some(PartListOp::Delete(idx));
                                        }
                                        if ui
                                            .add_enabled(
                                                can_add,
                                                egui::Button::new("Duplicate").small(),
                                            )
                                            .clicked()
                                        {
                                            pending_op = Some(PartListOp::Duplicate(idx));
                                        }
                                        if ui
                                            .add_enabled(
                                                !read_only && idx + 1 < part_count,
                                                egui::Button::new("Down").small(),
                                            )
                                            .clicked()
                                        {
                                            pending_op = Some(PartListOp::MoveDown(idx));
                                        }
                                        if ui
                                            .add_enabled(
                                                !read_only && idx > 0,
                                                egui::Button::new("Up").small(),
                                            )
                                            .clicked()
                                        {
                                            pending_op = Some(PartListOp::MoveUp(idx));
                                        }
                                    },
                                );
                            });
                            ui.add_space(6.0);

                            egui::Grid::new(("prgr_part_refs", key.id.0, idx))
                                .num_columns(2)
                                .spacing([12.0, 5.0])
                                .show(ui, |ui| {
                                    render_tag_picker(
                                        ui,
                                        &format!("prgr_p_{}_{idx}_{epoch}", key.id),
                                        "Projectile (proj)",
                                        &mut part.projectile_tag,
                                        &[FourCC(*b"proj")],
                                        project,
                                        catalog,
                                        read_only,
                                    );
                                    ui.end_row();
                                    render_tag_picker(
                                        ui,
                                        &format!("prgr_ap_{}_{idx}_{epoch}", key.id),
                                        "Alt Projectile (proj)",
                                        &mut part.alt_projectile_tag,
                                        &[FourCC(*b"proj")],
                                        project,
                                        catalog,
                                        read_only,
                                    );
                                    ui.end_row();
                                });
                            ui.add_space(4.0);
                            ui.add_enabled_ui(!read_only, |ui| {
                                egui::Grid::new(("prgr_part_vals", key.id.0, idx))
                                    .num_columns(4)
                                    .spacing([12.0, 5.0])
                                    .show(ui, |ui| {
                                        ui.label("Part Flags");
                                        render_hex_flag_field(ui, &mut part.flags, read_only);
                                        ui.label("Threshold");
                                        ui.add(egui::DragValue::new(&mut part.threshold));
                                        ui.end_row();

                                        ui.label("Count Min");
                                        ui.add(egui::DragValue::new(&mut part.count_min));
                                        ui.label("Count Delta");
                                        ui.add(egui::DragValue::new(&mut part.count_delta));
                                        ui.end_row();

                                        ui.label("Height Min");
                                        ui.add(egui::DragValue::new(&mut part.height_min));
                                        ui.label("Height Delta");
                                        ui.add(egui::DragValue::new(&mut part.height_delta));
                                        ui.end_row();
                                    });
                            });
                        });
                    ui.add_space(6.0);
                }
            },
        );

        let mut list_mutated = false;
        if let Some(op) = pending_op {
            match op {
                PartListOp::Add => {
                    if self.buf.value.parts.len() < M3EditableProjectileGroupTag::MAX_PARTS {
                        self.buf
                            .value
                            .parts
                            .push(M3EditableProjectileGroupPart::default());
                        list_mutated = true;
                    }
                }
                PartListOp::Duplicate(i) => {
                    if i < self.buf.value.parts.len()
                        && self.buf.value.parts.len() < M3EditableProjectileGroupTag::MAX_PARTS
                    {
                        let copy = self.buf.value.parts[i].clone();
                        self.buf.value.parts.insert(i + 1, copy);
                        list_mutated = true;
                    }
                }
                PartListOp::Delete(i) => {
                    if i < self.buf.value.parts.len() {
                        self.buf.value.parts.remove(i);
                        list_mutated = true;
                    }
                }
                PartListOp::MoveUp(i) => {
                    if i > 0 && i < self.buf.value.parts.len() {
                        self.buf.value.parts.swap(i, i - 1);
                        list_mutated = true;
                    }
                }
                PartListOp::MoveDown(i) => {
                    if i + 1 < self.buf.value.parts.len() {
                        self.buf.value.parts.swap(i, i + 1);
                        list_mutated = true;
                    }
                }
            }
        }
        if list_mutated {
            self.buf.edit_epoch = self.buf.edit_epoch.wrapping_add(1);
        }

        self.buf.record_with_ui(ui.ctx(), before);
    }
}
