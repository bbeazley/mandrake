use super::*;

impl LauncherApp {
    pub(super) fn render_modals(&mut self, ctx: &egui::Context) {
        let Some(modal) = self.modal.clone() else {
            return;
        };

        match modal {
            ModalDialog::ClonePreset {
                mut name_input,
                save_pending_edits,
            } => {
                let mut open = true;
                let mut submitted = false;
                let title = if save_pending_edits {
                    "Save as Custom Preset"
                } else {
                    "Clone Preset"
                };
                egui::Window::new(title)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.label("New custom preset name (stored as mandrake.<name>.toml):");
                        let resp = ui.add_sized(
                            Vec2::new(320.0, 28.0),
                            egui::TextEdit::singleline(&mut name_input),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            submitted = true;
                        }
                        let validation = validate_custom_name(&name_input).and_then(|valid| {
                            if self.store.custom_path(&valid).exists() {
                                Err(format!("Preset `{valid}` already exists"))
                            } else {
                                Ok(valid)
                            }
                        });
                        if let Err(err) = &validation {
                            ui.label(
                                RichText::new(err)
                                    .small()
                                    .color(Color32::from_rgb(245, 115, 115)),
                            );
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(validation.is_ok(), egui::Button::new("Create"))
                                .clicked()
                            {
                                submitted = true;
                            }
                            if ui.button("Cancel").clicked() {
                                open = false;
                            }
                        });
                    });

                if submitted {
                    let override_prefs = save_pending_edits.then_some(&self.prefs);
                    let override_controls = save_pending_edits.then_some(&self.controls);
                    let override_per_map = (self.state.preset.custom_name().is_some()
                        && self.per_map_is_dirty()
                        && self.per_map_validation.is_ok())
                    .then_some(self.per_map_text.as_str());
                    match self.store.clone_preset(
                        &self.state.preset,
                        &name_input,
                        override_prefs,
                        override_controls,
                        override_per_map,
                    ) {
                        Ok(new_id) => {
                            let label = new_id.display_name();
                            self.select_preset(new_id);
                            self.status_notice = Some(format!("Created custom preset `{label}`"));
                            self.modal = None;
                        }
                        Err(e) => {
                            self.error_notice = Some(e);
                            self.modal = Some(ModalDialog::ClonePreset {
                                name_input,
                                save_pending_edits,
                            });
                        }
                    }
                } else if open {
                    self.modal = Some(ModalDialog::ClonePreset {
                        name_input,
                        save_pending_edits,
                    });
                } else {
                    self.modal = None;
                }
            }
            ModalDialog::RenamePreset {
                old_name,
                mut new_name,
            } => {
                let mut open = true;
                let mut submitted = false;
                egui::Window::new("Rename Custom Preset")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.label(format!("Rename `{old_name}` to:"));
                        let resp = ui.add_sized(
                            Vec2::new(320.0, 28.0),
                            egui::TextEdit::singleline(&mut new_name),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            submitted = true;
                        }
                        let validation = validate_custom_name(&new_name).and_then(|valid| {
                            if valid != old_name && self.store.custom_path(&valid).exists() {
                                Err(format!("Preset `{valid}` already exists"))
                            } else {
                                Ok(valid)
                            }
                        });
                        if let Err(err) = &validation {
                            ui.label(
                                RichText::new(err)
                                    .small()
                                    .color(Color32::from_rgb(245, 115, 115)),
                            );
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(validation.is_ok(), egui::Button::new("Rename"))
                                .clicked()
                            {
                                submitted = true;
                            }
                            if ui.button("Cancel").clicked() {
                                open = false;
                            }
                        });
                    });

                if submitted {
                    match self.store.rename_preset(&old_name, &new_name) {
                        Ok(new_id) => {
                            let label = new_id.display_name();
                            self.state.on_preset_renamed(&old_name, &new_id);
                            self.select_preset(new_id);
                            self.status_notice = Some(format!("Renamed preset to `{label}`"));
                            self.modal = None;
                        }
                        Err(e) => {
                            self.error_notice = Some(e);
                            self.modal = Some(ModalDialog::RenamePreset { old_name, new_name });
                        }
                    }
                } else if open {
                    self.modal = Some(ModalDialog::RenamePreset { old_name, new_name });
                } else {
                    self.modal = None;
                }
            }
            ModalDialog::ConfirmDelete { name } => {
                let mut open = true;
                let mut confirm = false;
                egui::Window::new("Delete Custom Preset")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.label(format!(
                            "Delete custom preset `{name}` (mandrake.{name}.toml)?"
                        ));
                        ui.label(
                            RichText::new("This removes the file from disk and cannot be undone.")
                                .small()
                                .color(Color32::from_gray(170)),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Delete").color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(165, 48, 52)),
                                )
                                .clicked()
                            {
                                confirm = true;
                            }
                            if ui.button("Cancel").clicked() {
                                open = false;
                            }
                        });
                    });
                if confirm {
                    match self.store.delete_preset(&name) {
                        Ok(()) => {
                            self.state.on_preset_deleted(&name);
                            self.select_preset(PresetId::default());
                            self.status_notice = Some(format!("Deleted preset `{name}`"));
                            self.modal = None;
                        }
                        Err(e) => {
                            self.error_notice = Some(e);
                            self.modal = None;
                        }
                    }
                } else if !open {
                    self.modal = None;
                }
            }
            ModalDialog::ShippedPerMapDefaults => {
                let mut open = true;
                let mut insert_into_editor = false;
                let is_custom = self.state.preset.custom_name().is_some();
                egui::Window::new("Shipped Per-Map Defaults ([fog], [lighting], [water])")
                    .open(&mut open)
                    .default_size(Vec2::new(680.0, 480.0))
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            if ui.button("Copy All").clicked() {
                                ctx.copy_text(self.shipped_per_map_reference.clone());
                                self.status_notice =
                                    Some("Copied shipped per-map defaults.".to_owned());
                            }
                            if ui
                                .add_enabled(
                                    is_custom,
                                    egui::Button::new("Insert into Active Custom Preset"),
                                )
                                .clicked()
                            {
                                insert_into_editor = true;
                            }
                        });
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical()
                            .id_salt("shipped_per_map_modal_scroll")
                            .show(ui, |ui| {
                                let mut ro = self.shipped_per_map_reference.clone();
                                ui.add_sized(
                                    Vec2::new(ui.available_width(), 400.0),
                                    egui::TextEdit::multiline(&mut ro)
                                        .font(egui::TextStyle::Monospace)
                                        .interactive(false),
                                );
                            });
                    });
                if insert_into_editor {
                    if self.per_map_text.trim().is_empty() {
                        self.per_map_text = self.shipped_per_map_reference.clone();
                    } else {
                        self.per_map_text.push_str("\n\n");
                        self.per_map_text.push_str(&self.shipped_per_map_reference);
                    }
                    self.per_map_validation = validate_per_map_toml(&self.per_map_text);
                    self.modal = None;
                } else if !open {
                    self.modal = None;
                }
            }
        }
    }
}
