use egui::{Color32, CornerRadius, Margin, RichText, Sense, Stroke, Vec2};

use crate::colormap_paint::{ColormapBrushMode, ColormapBrushShape};
use crate::mesh_edit::{AxisMode, BrushShape, MeshEditTool};
use crate::overlays::TERRAIN_TYPES;
use crate::picking::ClickTarget;
use crate::theme::BallisticPalette;

use super::{ColormapAccess, MeshEditorSession, MeshUiAction};

impl MeshEditorSession {
    pub fn render_tools_sidebar(
        &mut self,
        ui: &mut egui::Ui,
        is_read_only: bool,
        colormap_access: ColormapAccess,
        actions: &mut Vec<MeshUiAction>,
    ) {
        let palette = BallisticPalette::for_ui(ui);
        egui::ScrollArea::vertical()
            .id_salt("mesh_tools_sidebar_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if is_read_only {
                    egui::Frame::new()
                        .fill(palette.readonly_banner_bg)
                        .stroke(Stroke::new(1.0, palette.readonly_banner_border))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::same(6))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Read-Only Archive Mesh")
                                    .small()
                                    .strong()
                                    .color(palette.readonly_banner_text),
                            );
                            if ui
                                .button(RichText::new("Copy Mesh to Active Plugin to Edit").small())
                                .clicked()
                            {
                                actions.push(MeshUiAction::CopyMeshToPlugin);
                            }
                        });
                    ui.add_space(4.0);
                }

                ui.horizontal(|ui| {
                    let undo_text = self
                        .undo
                        .undo_label()
                        .map_or_else(|| "Undo".to_owned(), |l| format!("Undo ({l})"));
                    let redo_text = self
                        .undo
                        .redo_label()
                        .map_or_else(|| "Redo".to_owned(), |l| format!("Redo ({l})"));
                    if ui
                        .add_enabled(
                            !is_read_only && self.undo.can_undo(),
                            egui::Button::new("Undo").small(),
                        )
                        .on_hover_text(undo_text)
                        .clicked()
                    {
                        actions.push(MeshUiAction::Undo);
                    }
                    if ui
                        .add_enabled(
                            !is_read_only && self.undo.can_redo(),
                            egui::Button::new("Redo").small(),
                        )
                        .on_hover_text(redo_text)
                        .clicked()
                    {
                        actions.push(MeshUiAction::Redo);
                    }
                });
                ui.separator();

                ui.label(RichText::new("Tools (T cycles)").small().strong());
                for tool in MeshEditTool::ALL {
                    let selected = self.tool == tool;
                    if ui.selectable_label(selected, tool.label()).clicked() {
                        self.set_tool(tool);
                    }
                }
                ui.separator();

                match self.tool {
                    MeshEditTool::PullGrid | MeshEditTool::SmoothGrid => {
                        self.render_brush_controls(ui, true);
                        self.render_plateau_clamps(ui);
                    }
                    MeshEditTool::BandGrid => {
                        ui.label(
                            RichText::new(format!(
                                "Selected cells: {}",
                                self.selected_cells.len()
                            ))
                            .small(),
                        );
                        ui.horizontal(|ui| {
                            if ui.small_button("Clear Sel").clicked() {
                                self.selected_cells.clear();
                            }
                            if ui.small_button("Select All").clicked() {
                                self.selected_cells = (0..self.editable.mesh.cells.len()).collect();
                            }
                        });
                        ui.label(
                            RichText::new("Drag box to select; drag selected cell vertically to raise/lower.")
                                .small()
                                .color(palette.muted_text),
                        );
                        self.render_plateau_clamps(ui);
                    }
                    MeshEditTool::TerrainType => {
                        self.render_brush_controls(ui, false);
                        ui.add_space(4.0);
                        ui.label(RichText::new("Terrain Type").small().strong());
                        for info in TERRAIN_TYPES {
                            let c = Color32::from_rgb(
                                (info.color[0] * 255.0).round() as u8,
                                (info.color[1] * 255.0).round() as u8,
                                (info.color[2] * 255.0).round() as u8,
                            );
                            let selected = self.brush.target_terrain_type == info.index;
                            ui.horizontal(|ui| {
                                let (swatch, _) =
                                    ui.allocate_exact_size(Vec2::splat(11.0), Sense::hover());
                                ui.painter().rect_filled(swatch, 2.0, c);
                                ui.painter().rect_stroke(
                                    swatch,
                                    2.0,
                                    Stroke::new(1.0, palette.panel_border),
                                    egui::StrokeKind::Inside,
                                );
                                if ui
                                    .selectable_label(
                                        selected,
                                        RichText::new(format!("{}: {}", info.index, info.name))
                                            .small(),
                                    )
                                    .clicked()
                                {
                                    self.brush.target_terrain_type = info.index;
                                }
                            });
                        }
                    }
                    MeshEditTool::WaterMedia => {
                        self.render_brush_controls(ui, false);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Media Height:").small());
                            let mut h_world = f32::from(self.brush.target_media_height) / 512.0;
                            if ui
                                .add(
                                    egui::DragValue::new(&mut h_world)
                                        .speed(0.05)
                                        .range(-63.0..=63.0),
                                )
                                .changed()
                            {
                                self.brush.target_media_height = (h_world * 512.0)
                                    .round()
                                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                                    as i16;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.water_erase_mode, false, "Paint Media");
                            ui.selectable_value(&mut self.water_erase_mode, true, "Erase Media");
                        });
                    }
                    MeshEditTool::BandMarkers => {
                        ui.label(
                            RichText::new(format!(
                                "Selected markers: {}",
                                self.selected_markers.len()
                            ))
                            .small(),
                        );
                        ui.checkbox(&mut self.marker_place_mode, "Click-Place Mode");
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut self.brush.axis_mode,
                                AxisMode::Local,
                                "Local Axis",
                            );
                            ui.selectable_value(
                                &mut self.brush.axis_mode,
                                AxisMode::World,
                                "World Axis",
                            );
                        });
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(
                                    !is_read_only && !self.selected_markers.is_empty(),
                                    egui::Button::new("Edit Marker...").small(),
                                )
                                .clicked()
                            {
                                actions.push(MeshUiAction::OpenEditMarkerDialog);
                            }
                            if ui
                                .add_enabled(
                                    !is_read_only && !self.selected_markers.is_empty(),
                                    egui::Button::new("Delete").small(),
                                )
                                .clicked()
                            {
                                self.run_delete_selected_markers(actions);
                            }
                            if ui
                                .add_enabled(
                                    !self.selected_markers.is_empty(),
                                    egui::Button::new("Clear Sel").small(),
                                )
                                .clicked()
                            {
                                self.selected_markers.clear();
                            }
                        });
                        if !is_read_only && !self.selected_markers.is_empty() {
                            ui.horizontal(|ui| {
                                if ui.small_button("Yaw -15°").clicked() {
                                    self.rotate_selected_markers_step(-15.0, actions);
                                }
                                if ui.small_button("Yaw +15°").clicked() {
                                    self.rotate_selected_markers_step(15.0, actions);
                                }
                            });
                        }
                        ui.label(
                            RichText::new(
                                "Click/box select; Shift multi; Alt+click team; drag XZ, Shift+drag Z; Ctrl+click place.",
                            )
                            .small()
                            .color(palette.muted_text),
                        );
                    }
                    MeshEditTool::ColormapPaint => {
                        match colormap_access {
                            ColormapAccess::MissingTag => {
                                egui::Frame::new()
                                    .fill(palette.warn_banner_bg)
                                    .stroke(Stroke::new(1.0, palette.warn_banner_border))
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin::same(6))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(
                                                "No terrain colormap (terrain_txst) assigned in Mesh Header.",
                                            )
                                            .small()
                                            .color(palette.warn_banner_text),
                                        );
                                    });
                                ui.add_space(4.0);
                            }
                            ColormapAccess::ReadOnly(txst_key) => {
                                egui::Frame::new()
                                    .fill(palette.readonly_banner_bg)
                                    .stroke(Stroke::new(1.0, palette.readonly_banner_border))
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin::same(6))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "Colormap {txst_key} is read-only"
                                            ))
                                            .small()
                                            .strong()
                                            .color(palette.readonly_banner_text),
                                        );
                                        if ui
                                            .button(
                                                RichText::new("Copy Colormap to Plugin").small(),
                                            )
                                            .clicked()
                                        {
                                            actions.push(MeshUiAction::CopyColormapToPlugin);
                                        }
                                    });
                                ui.add_space(4.0);
                            }
                            ColormapAccess::Editable(_) => {}
                        }

                        if let Some(err) = self.colormap_error.as_deref() {
                            ui.colored_label(palette.status_error_text, RichText::new(err).small());
                            ui.add_space(4.0);
                        }

                        ui.label(RichText::new("Brush Mode").small().strong());
                        ui.horizontal_wrapped(|ui| {
                            for mode in ColormapBrushMode::ALL {
                                ui.selectable_value(
                                    &mut self.colormap_brush.mode,
                                    mode,
                                    RichText::new(mode.label()).small(),
                                );
                            }
                        });

                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Shape:").small());
                            for shape in ColormapBrushShape::ALL {
                                ui.selectable_value(
                                    &mut self.colormap_brush.shape,
                                    shape,
                                    RichText::new(shape.label()).small(),
                                );
                            }
                        });

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Color:").small());
                            ui.color_edit_button_srgb(&mut self.colormap_brush.color);
                            let [r, g, b] = self.colormap_brush.color;
                            ui.label(
                                RichText::new(format!("#{r:02X}{g:02X}{b:02X}"))
                                    .monospace()
                                    .small()
                                    .color(palette.muted_text),
                            );
                        });

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Size (px):").small());
                            ui.add(
                                egui::DragValue::new(&mut self.colormap_brush.radius_px)
                                    .speed(0.5)
                                    .range(1.0..=128.0),
                            );
                        });

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Softness:").small());
                            let mut pct = self.colormap_brush.softness * 100.0;
                            if ui
                                .add(
                                    egui::DragValue::new(&mut pct)
                                        .speed(2.0)
                                        .range(0.0..=100.0)
                                        .suffix("%"),
                                )
                                .changed()
                            {
                                self.colormap_brush.softness = (pct / 100.0).clamp(0.0, 1.0);
                            }
                        });

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Opacity:").small());
                            let mut pct = self.colormap_brush.opacity * 100.0;
                            if ui
                                .add(
                                    egui::DragValue::new(&mut pct)
                                        .speed(2.0)
                                        .range(1.0..=100.0)
                                        .suffix("%"),
                                )
                                .changed()
                            {
                                self.colormap_brush.opacity = (pct / 100.0).clamp(0.01, 1.0);
                            }
                        });

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("JPEG Quality:").small());
                            ui.add(
                                egui::DragValue::new(&mut self.colormap_quality)
                                    .speed(1.0)
                                    .range(1..=100),
                            );
                        });

                        ui.add_space(4.0);
                        if ui.small_button("Bake Lightmap...").clicked() {
                            actions.push(MeshUiAction::OpenBakeLightmapModal);
                        }
                        if let Some(canvas) = self.colormap_canvas.as_ref() {
                            ui.label(
                                RichText::new(format!(
                                    "Canvas: {}x{} px ({}x{} tiles)",
                                    canvas.width(),
                                    canvas.height(),
                                    canvas.tiles_x(),
                                    canvas.tiles_y(),
                                ))
                                .small()
                                .color(palette.muted_text),
                            );
                        }
                        ui.label(
                            RichText::new(
                                "Click/drag on terrain to paint. Eyedropper samples active color.",
                            )
                            .small()
                            .color(palette.muted_text),
                        );
                    }
                }

                ui.separator();
                ui.label(RichText::new("Click Grid").small().strong());
                ui.horizontal_wrapped(|ui| {
                    for target in ClickTarget::ALL {
                        ui.selectable_value(&mut self.brush.click_target, target, target.label());
                    }
                });

                ui.add_space(4.0);
                ui.label(RichText::new("Modify Grids").small().strong());
                ui.checkbox(&mut self.brush.modify.render, "Render Grid");
                ui.checkbox(&mut self.brush.modify.physics, "Physics Grid");
                ui.checkbox(&mut self.brush.modify.media, "Media Grid");
                ui.checkbox(
                    &mut self.brush.modify.markers_with_mesh,
                    "Modify Markers with Mesh",
                );

                ui.separator();
                ui.label(RichText::new("Utilities").small().strong());
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("F1 Ren=Phys").small())
                        .clicked()
                    {
                        self.run_f1_render_eq_physical(actions);
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("F2 Phys=Ren").small())
                        .clicked()
                    {
                        self.run_f2_physical_eq_render(actions);
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("F3 Auto Media").small())
                        .clicked()
                    {
                        self.run_f3_auto_media_terrain(actions);
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("F5 Raise Edges").small())
                        .clicked()
                    {
                        self.run_f5_raise_edges(actions);
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("Clear Pitch/Roll").small())
                        .clicked()
                    {
                        self.run_clear_pitch_roll(actions);
                    }
                });
            });
    }

    fn render_brush_controls(&mut self, ui: &mut egui::Ui, show_softness: bool) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.brush.shape, BrushShape::Round, "Round");
            ui.selectable_value(&mut self.brush.shape, BrushShape::Square, "Square");
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Width (< >):").small());
            ui.add(
                egui::DragValue::new(&mut self.brush.radius)
                    .speed(0.25)
                    .range(0.5..=32.0),
            );
        });
        if show_softness {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Soft ([ ]):").small());
                let mut pct = self.brush.softness * 100.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut pct)
                            .speed(2.0)
                            .range(0.0..=100.0)
                            .suffix("%"),
                    )
                    .changed()
                {
                    self.brush.softness = (pct / 100.0).clamp(0.0, 1.0);
                }
            });
        }
    }

    fn render_plateau_clamps(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.brush.clamp_min_enabled, "Min Y");
            ui.add_enabled(
                self.brush.clamp_min_enabled,
                egui::DragValue::new(&mut self.brush.clamp_min)
                    .speed(0.1)
                    .range(-63.0..=63.0),
            );
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.brush.clamp_max_enabled, "Max Y");
            ui.add_enabled(
                self.brush.clamp_max_enabled,
                egui::DragValue::new(&mut self.brush.clamp_max)
                    .speed(0.1)
                    .range(-63.0..=63.0),
            );
        });
    }
}
