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
                        let palette = LauncherPalette::for_ui(ui);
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
                            ui.label(RichText::new(err).small().color(palette.status_error_text));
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
                        let palette = LauncherPalette::for_ui(ui);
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
                            ui.label(RichText::new(err).small().color(palette.status_error_text));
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
                        let palette = LauncherPalette::for_ui(ui);
                        ui.label(format!(
                            "Delete custom preset `{name}` (mandrake.{name}.toml)?"
                        ));
                        ui.label(
                            RichText::new("This removes the file from disk and cannot be undone.")
                                .small()
                                .color(palette.muted_text),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Delete").color(palette.danger_btn_text),
                                    )
                                    .fill(palette.danger_btn_bg),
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

    pub(super) fn render_update_modal(&mut self, ctx: &egui::Context) {
        let Some((phase, target, is_open)) = self
            .update_modal
            .as_ref()
            .map(|m| (m.phase.clone(), m.target, m.open))
        else {
            return;
        };
        if !is_open {
            return;
        }

        let game_running = self.running_rx.is_some();
        let mut close_modal = false;
        let mut hide_only = false;
        let mut trigger_recheck = false;
        let mut trigger_install = false;
        let mut trigger_relaunch = false;
        let mut open_external_url: Option<String> = None;

        egui::Window::new("Mandrake Update")
            .collapsible(false)
            .resizable(false)
            .min_width(520.0)
            .max_width(520.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                let palette = LauncherPalette::for_ui(ui);

                egui::Frame::group(ui.style())
                    .fill(palette.card_bg)
                    .stroke(Stroke::new(1.0, palette.card_border))
                    .inner_margin(Margin::same(10))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Installed: v{CURRENT_VERSION}"))
                                    .strong()
                                    .color(palette.body_text),
                            );
                            if let Some(rel) = phase.release() {
                                ui.add_space(12.0);
                                let latest_color = match &phase {
                                    UpdatePhase::UpToDate { .. }
                                    | UpdatePhase::Installed { .. } => palette.status_ok_text,
                                    _ => palette.accent_text,
                                };
                                ui.label(
                                    RichText::new(format!("Latest: {}", rel.tag_name))
                                        .strong()
                                        .color(latest_color),
                                );
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(target.display_name())
                                            .small()
                                            .color(palette.muted_text),
                                    );
                                },
                            );
                        });
                    });

                ui.add_space(10.0);

                match &phase {
                    UpdatePhase::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Checking GitHub Releases for updates...")
                                    .color(palette.body_text),
                            );
                        });
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if ui.button("Cancel").clicked() {
                                close_modal = true;
                            }
                        });
                    }
                    UpdatePhase::UpToDate { release } => {
                        ui.label(
                            RichText::new(format!(
                                "You are up to date (v{CURRENT_VERSION})."
                            ))
                            .strong()
                            .color(palette.status_ok_text),
                        );
                        render_release_notes_box(ui, &release.body, &palette);
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui.button("Check Again").clicked() {
                                trigger_recheck = true;
                            }
                            if ui.button("Open Release Page").clicked() {
                                open_external_url = Some(release.html_url.clone());
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Close").clicked() {
                                        close_modal = true;
                                    }
                                },
                            );
                        });
                    }
                    UpdatePhase::Available {
                        release,
                        install_check,
                    } => {
                        egui::Frame::group(ui.style())
                            .fill(palette.info_banner_bg)
                            .stroke(Stroke::new(1.0, palette.info_banner_border))
                            .inner_margin(Margin::same(10))
                            .corner_radius(CornerRadius::same(6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!(
                                        "Mandrake {} is available.",
                                        release.tag_name
                                    ))
                                    .strong()
                                    .color(palette.info_banner_text),
                                );
                                if let Some(asset) = &release.asset {
                                    let size_label = if asset.size > 0 {
                                        format!(" ({})", crate::format_bytes(asset.size))
                                    } else {
                                        String::new()
                                    };
                                    let checksum_note = if release.checksums_asset.is_some() {
                                        "  |  SHA-256 verified"
                                    } else {
                                        "  |  SHA256SUMS.txt missing"
                                    };
                                    ui.label(
                                        RichText::new(format!(
                                            "Package: {}{size_label}{checksum_note}",
                                            asset.name
                                        ))
                                        .small()
                                        .color(palette.info_banner_text),
                                    );
                                }
                            });

                        render_release_notes_box(ui, &release.body, &palette);

                        let disabled_reason = if release.asset.is_none() {
                            Some(format!(
                                "No prebuilt archive found for {}. Download manually from GitHub Releases.",
                                target.display_name()
                            ))
                        } else if release.checksums_asset.is_none() {
                            Some(
                                "Release is missing SHA256SUMS.txt; automatic installation requires SHA-256 verification. Download manually from GitHub Releases."
                                    .to_owned(),
                            )
                        } else if let Err(reason) = install_check {
                            Some(reason.clone())
                        } else if game_running {
                            Some("Close the running game before installing an update.".to_owned())
                        } else {
                            None
                        };

                        if let Some(reason) = &disabled_reason {
                            ui.add_space(6.0);
                            egui::Frame::group(ui.style())
                                .fill(palette.warn_banner_bg)
                                .stroke(Stroke::new(1.0, palette.warn_banner_border))
                                .inner_margin(Margin::same(8))
                                .corner_radius(CornerRadius::same(6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(reason)
                                            .small()
                                            .color(palette.warn_banner_text),
                                    );
                                });
                        }

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            let can_install = disabled_reason.is_none();
                            let (fill, text_color) = if can_install {
                                (palette.play_enabled_bg, palette.play_enabled_text)
                            } else {
                                (palette.play_disabled_bg, palette.play_disabled_text)
                            };
                            let btn = egui::Button::new(
                                RichText::new("Download & Install")
                                    .strong()
                                    .color(text_color),
                            )
                            .fill(fill);
                            let resp = ui.add_enabled(can_install, btn);
                            if let Some(reason) = &disabled_reason {
                                resp.clone().on_disabled_hover_text(reason);
                            }
                            if resp.clicked() {
                                trigger_install = true;
                            }

                            if ui.button("Check Again").clicked() {
                                trigger_recheck = true;
                            }
                            if ui.button("Open Release Page").clicked() {
                                open_external_url = Some(release.html_url.clone());
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Close").clicked() {
                                        close_modal = true;
                                    }
                                },
                            );
                        });
                    }
                    UpdatePhase::Downloading {
                        release,
                        downloaded,
                        total,
                    } => {
                        let asset_name = release
                            .asset
                            .as_ref()
                            .map_or("release archive", |a| a.name.as_str());
                        ui.label(
                            RichText::new(format!("Downloading {asset_name}..."))
                                .strong()
                                .color(palette.body_text),
                        );
                        ui.add_space(6.0);
                        let (fraction, progress_text) = match *total {
                            Some(t) if t > 0 => {
                                let frac = (*downloaded as f32 / t as f32).clamp(0.0, 1.0);
                                let pct = frac * 100.0;
                                (
                                    frac,
                                    format!(
                                        "{} / {} ({pct:.0}%)",
                                        crate::format_bytes(*downloaded),
                                        crate::format_bytes(t)
                                    ),
                                )
                            }
                            _ => (
                                0.0,
                                format!("{} downloaded...", crate::format_bytes(*downloaded)),
                            ),
                        };
                        let mut bar = egui::ProgressBar::new(fraction).text(progress_text);
                        if total.is_none_or(|t| t == 0) {
                            bar = bar.animate(true);
                        }
                        ui.add(bar);
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Please wait while the update downloads.")
                                .small()
                                .color(palette.muted_text),
                        );
                    }
                    UpdatePhase::Verifying { .. } => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new(
                                    "Verifying SHA-256 checksum against SHA256SUMS.txt...",
                                )
                                .strong()
                                .color(palette.body_text),
                            );
                        });
                    }
                    UpdatePhase::Installing { .. } => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Extracting and installing update...")
                                    .strong()
                                    .color(palette.body_text),
                            );
                        });
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Your mandrake.toml configuration, saves, films, and plugins will not be modified.",
                            )
                            .small()
                            .color(palette.muted_text),
                        );
                    }
                    UpdatePhase::Installed { release, outcome } => {
                        egui::Frame::group(ui.style())
                            .fill(palette.info_banner_bg)
                            .stroke(Stroke::new(1.0, palette.info_banner_border))
                            .inner_margin(Margin::same(10))
                            .corner_radius(CornerRadius::same(6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!(
                                        "Mandrake {} installed successfully!",
                                        release.tag_name
                                    ))
                                    .strong()
                                    .color(palette.status_ok_text),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "Updated {} item(s). Your configuration, saves, films, and plugins were preserved.",
                                        outcome.updated_files.len()
                                    ))
                                    .small()
                                    .color(palette.info_banner_text),
                                );
                            });

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Restart Launcher")
                                            .strong()
                                            .color(palette.play_enabled_text),
                                    )
                                    .fill(palette.play_enabled_bg),
                                )
                                .clicked()
                            {
                                trigger_relaunch = true;
                            }
                            if ui.button("Open Release Page").clicked() {
                                open_external_url = Some(release.html_url.clone());
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Later").clicked() {
                                        hide_only = true;
                                    }
                                },
                            );
                        });
                    }
                    UpdatePhase::Error { message, release } => {
                        egui::Frame::group(ui.style())
                            .fill(palette.error_banner_bg)
                            .stroke(Stroke::new(1.0, palette.error_banner_border))
                            .inner_margin(Margin::same(10))
                            .corner_radius(CornerRadius::same(6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(message).color(palette.error_banner_text),
                                );
                            });

                        let release_url = release
                            .as_ref()
                            .map_or(GITHUB_RELEASES_PAGE_URL, |r| r.html_url.as_str())
                            .to_owned();

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui.button("Try Again").clicked() {
                                trigger_recheck = true;
                            }
                            if ui.button("Open GitHub Releases").clicked() {
                                open_external_url = Some(release_url);
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Close").clicked() {
                                        close_modal = true;
                                    }
                                },
                            );
                        });
                    }
                }
            });

        if let Some(url) = open_external_url
            && let Err(err) = open_url(&url)
        {
            self.error_notice = Some(format!("Failed to open browser: {err}"));
        }
        if trigger_recheck {
            self.start_update_check(Some(ctx));
        } else if trigger_install {
            self.start_update_install(Some(ctx));
        } else if trigger_relaunch {
            self.trigger_relaunch_after_update(ctx);
        } else if hide_only {
            if let Some(m) = self.update_modal.as_mut() {
                m.open = false;
            }
        } else if close_modal {
            self.update_modal = None;
            self.update_rx = None;
        }
    }
}

fn render_release_notes_box(ui: &mut egui::Ui, body: &str, palette: &LauncherPalette) {
    ui.add_space(8.0);
    ui.label(
        RichText::new("Release Notes")
            .small()
            .strong()
            .color(palette.secondary_text),
    );
    ui.add_space(2.0);
    egui::Frame::group(ui.style())
        .fill(palette.card_bg)
        .stroke(Stroke::new(1.0, palette.card_border))
        .inner_margin(Margin::same(8))
        .corner_radius(CornerRadius::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("update_release_notes_scroll")
                .max_height(190.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let trimmed = body.trim();
                    if trimmed.is_empty() {
                        ui.label(
                            RichText::new("No release notes provided.")
                                .italics()
                                .color(palette.muted_text),
                        );
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new(trimmed).size(12.5).color(palette.body_text),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    }
                });
        });
}
