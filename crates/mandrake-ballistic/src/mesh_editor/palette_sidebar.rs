use egui::{CornerRadius, Margin, RichText, Stroke};
use mandrake_common::FourCC;

use crate::mesh_edit::{
    MeshEditTool, PALETTE_TYPE_OPTIONS, cmd_delete_palette, palette_marker_counts,
    palette_type_label, palette_type_tag_group, select_markers_for_palette,
};
use crate::theme::BallisticPalette;
use crate::undo::MeshSyncScope;

use super::{M2PaletteSidebarView, MeshEditorSession, MeshUiAction};

impl MeshEditorSession {
    pub fn render_palette_sidebar(
        &mut self,
        ui: &mut egui::Ui,
        is_read_only: bool,
        tag_name_lookup: impl Fn(FourCC, FourCC) -> Option<String>,
        m2_view: Option<&M2PaletteSidebarView>,
        actions: &mut Vec<MeshUiAction>,
    ) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Marker Palette").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("x").clicked() {
                    self.show_palette_sidebar = false;
                }
            });
        });

        let palette = BallisticPalette::for_ui(ui);
        if let Some(m2) = m2_view {
            egui::Frame::new()
                .fill(palette.card_bg)
                .stroke(Stroke::new(
                    1.0,
                    if m2.imbalance.is_some() {
                        palette.warn_banner_border
                    } else {
                        palette.card_border
                    },
                ))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Myth II Team Budgets")
                                .small()
                                .strong()
                                .color(palette.heading_text),
                        );
                        let mode_lbl = if m2.native_m2_units {
                            "Native M2"
                        } else {
                            "M3->M2 Map"
                        };
                        let mode_col = if m2.native_m2_units {
                            palette.status_ok_text
                        } else {
                            palette.accent_text
                        };
                        ui.label(RichText::new(mode_lbl).small().color(mode_col));
                    });

                    if m2.budgets.is_empty() {
                        ui.label(
                            RichText::new("No unit markers placed.")
                                .small()
                                .color(palette.muted_text),
                        );
                    } else {
                        for b in &m2.budgets {
                            let team_lbl = if b.team_index < 0 {
                                "Neutral".to_owned()
                            } else {
                                format!("Team {}", b.team_index)
                            };
                            let text_color = match &m2.imbalance {
                                Some(imb)
                                    if b.team_index == imb.min_team
                                        || b.team_index == imb.max_team =>
                                {
                                    palette.status_warn_text
                                }
                                _ => palette.body_text,
                            };
                            let inv_suffix = if b.invisible_unit_count > 0 {
                                format!(" +{} inv", b.invisible_unit_count)
                            } else {
                                String::new()
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{team_lbl}: {} pts ({}u{inv_suffix})",
                                    b.total_points, b.visible_unit_count
                                ))
                                .small()
                                .color(text_color),
                            );
                        }
                    }

                    if let Some(imb) = &m2.imbalance {
                        ui.label(
                            RichText::new(format!(
                                "Imbalance: T{} ({}) vs T{} ({}) [diff {} pts]",
                                imb.max_team,
                                imb.max_points,
                                imb.min_team,
                                imb.min_points,
                                imb.difference
                            ))
                            .small()
                            .strong()
                            .color(palette.status_warn_text),
                        );
                    }

                    if !m2.native_m2_units && !is_read_only {
                        ui.add_space(2.0);
                        if ui
                            .small_button("Convert Units to Native M2")
                            .on_hover_text(
                                "Rewrite unit palettes to resolved Myth II unit FourCCs and mark native_m2_units = true",
                            )
                            .clicked()
                        {
                            actions.push(MeshUiAction::ConvertMeshToNativeM2);
                        }
                    }
                });
            ui.add_space(4.0);
        }

        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(self.palette_type_filter.is_none(), "All")
                .clicked()
            {
                self.palette_type_filter = None;
            }
            for &(ty, label, _) in &PALETTE_TYPE_OPTIONS {
                if ui
                    .selectable_label(self.palette_type_filter == Some(ty), label)
                    .clicked()
                {
                    self.palette_type_filter = Some(ty);
                }
            }
        });

        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!is_read_only, egui::Button::new("New").small())
                .clicked()
            {
                actions.push(MeshUiAction::OpenNewPaletteDialog);
            }
            let has_sel = self.selected_palette.is_some();
            if ui
                .add_enabled(!is_read_only && has_sel, egui::Button::new("Edit").small())
                .clicked()
                && let Some(idx) = self.selected_palette
            {
                actions.push(MeshUiAction::OpenEditPaletteDialog(idx));
            }
            if ui
                .add_enabled(
                    !is_read_only && has_sel,
                    egui::Button::new("Delete").small(),
                )
                .clicked()
                && let Some(idx) = self.selected_palette
                && let Some(cmd) = cmd_delete_palette(&mut self.editable, idx)
            {
                self.undo.push(cmd);
                self.clamp_selections();
                actions.push(MeshUiAction::PersistAndSync {
                    scope: MeshSyncScope::MARKERS,
                    status: "Deleted marker palette entry".to_owned(),
                });
            }
            if ui
                .add_enabled(has_sel, egui::Button::new("Select").small())
                .clicked()
                && let Some(idx) = self.selected_palette
            {
                self.selected_markers = select_markers_for_palette(&self.editable, idx);
                self.tool = MeshEditTool::BandMarkers;
                actions.push(MeshUiAction::StatusMessage(format!(
                    "Selected {} marker(s) for palette #{idx}",
                    self.selected_markers.len()
                )));
            }
        });
        ui.separator();

        let counts = palette_marker_counts(&self.editable);
        egui::ScrollArea::vertical()
            .id_salt("marker_palette_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.editable.mesh.palettes.is_empty() {
                    ui.label(
                        RichText::new("No palettes on mesh. Click New to add one.")
                            .small()
                            .color(palette.muted_text),
                    );
                    return;
                }
                for (gi, pal) in self.editable.mesh.palettes.iter().enumerate() {
                    if let Some(filter_ty) = self.palette_type_filter
                        && pal.marker_type != filter_ty
                    {
                        continue;
                    }
                    let (vis, inv) = counts.get(gi).copied().unwrap_or((0, 0));
                    let type_label = palette_type_label(pal.marker_type);
                    let mut text_color = None;
                    let row = if let Some(m2_row) = m2_view.and_then(|v| v.unit_rows.get(&gi)) {
                        if m2_row.is_missing {
                            text_color = Some(palette.status_error_text);
                            format!(
                                "[{type_label}] {} (MISSING M2)  T:{}  ({vis}/{inv})",
                                m2_row.original_tag,
                                pal.team_index()
                            )
                        } else if m2_row.original_tag != m2_row.resolved_m2_tag {
                            format!(
                                "[{type_label}] {}->{} {} ({}pt)  T:{}  ({vis}/{inv})",
                                m2_row.original_tag,
                                m2_row.resolved_m2_tag,
                                m2_row.unit_name,
                                m2_row.point_cost,
                                pal.team_index()
                            )
                        } else {
                            format!(
                                "[{type_label}] {} {} ({}pt)  T:{}  ({vis}/{inv})",
                                m2_row.resolved_m2_tag,
                                m2_row.unit_name,
                                m2_row.point_cost,
                                pal.team_index()
                            )
                        }
                    } else {
                        let tag_desc = palette_type_tag_group(pal.marker_type)
                            .and_then(|grp| tag_name_lookup(grp, pal.tag_id))
                            .unwrap_or_else(|| {
                                if u32::from_be_bytes(pal.tag_id.0) == u32::MAX {
                                    "(observer)".to_owned()
                                } else {
                                    pal.tag_id.to_string()
                                }
                            });
                        format!(
                            "[{type_label}] {tag_desc}  T:{}  ({vis}/{inv})",
                            pal.team_index()
                        )
                    };
                    let selected = self.selected_palette == Some(gi);
                    let mut rich = RichText::new(row).small();
                    if let Some(col) = text_color {
                        rich = rich.color(col);
                    }
                    let resp = ui.selectable_label(selected, rich);
                    if resp.clicked() {
                        self.selected_palette = Some(gi);
                    }
                    if resp.double_clicked() && !is_read_only {
                        self.selected_palette = Some(gi);
                        actions.push(MeshUiAction::OpenEditPaletteDialog(gi));
                    }
                }
            });
    }
}
