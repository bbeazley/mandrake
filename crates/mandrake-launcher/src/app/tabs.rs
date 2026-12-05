use super::*;

impl LauncherApp {
    pub(super) fn render_games_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(
                    "Click a game card to choose which game to play. Data folders are stored once globally in mandrake.toml ([game]) and shared across all presets.",
                )
                .color(Color32::from_gray(180)),
            );
            if ui.button("Rescan Folders").clicked() {
                self.folders.refresh_auto_detect();
                self.interface_plugins_cache = (None, Vec::new());
                for g in ALL_GAMES {
                    self.sync_folder_input(g);
                }
                self.status_notice = Some("Rescanned game folders.".to_owned());
            }
        });
        ui.add_space(8.0);

        for game in ALL_GAMES {
            let idx = Self::game_index(game);
            let validation = self.folders.validation(game).clone();
            let auto_detected = self.folders.is_auto_detected(game);
            let is_selected = self.state.game == game;
            let current_default = self.resolved_default_preset(game);
            let custom_names = self.store.custom_names().to_vec();
            let mut apply_now = false;
            let mut browse_now = false;
            let mut clear_now = false;
            let mut chosen_default: Option<PresetId> = None;
            let mut inner_interacted = false;

            let card = ui.scope_builder(
                egui::UiBuilder::new()
                    .id_salt(("game_card", idx))
                    .sense(egui::Sense::click()),
                |ui| {
                    let card_resp = ui.response();
                    let hovered = card_resp.hovered();
                    if !is_selected && hovered {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let (fill, stroke) = if is_selected {
                        (
                            Color32::from_rgb(28, 39, 56),
                            Stroke::new(1.5, Color32::from_rgb(86, 152, 238)),
                        )
                    } else if hovered {
                        (
                            Color32::from_rgb(31, 36, 46),
                            Stroke::new(1.0, Color32::from_rgb(84, 102, 132)),
                        )
                    } else {
                        (
                            Color32::from_rgb(26, 29, 36),
                            Stroke::new(1.0, Color32::from_rgb(48, 53, 66)),
                        )
                    };

                    egui::Frame::group(ui.style())
                        .fill(fill)
                        .stroke(stroke)
                        .inner_margin(Margin::symmetric(11, 9))
                        .corner_radius(CornerRadius::same(8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.style_mut().interaction.selectable_labels = false;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(game_label(game)).size(15.0).strong().color(
                                        if is_selected {
                                            Color32::from_rgb(242, 247, 255)
                                        } else {
                                            Color32::from_rgb(228, 234, 244)
                                        },
                                    ),
                                );
                                if is_selected {
                                    egui::Frame::new()
                                        .fill(Color32::from_rgb(44, 96, 168))
                                        .stroke(Stroke::new(1.0, Color32::from_rgb(104, 164, 245)))
                                        .inner_margin(Margin::symmetric(7, 2))
                                        .corner_radius(CornerRadius::same(10))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("Selected")
                                                    .small()
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            );
                                        });
                                } else if hovered {
                                    ui.label(
                                        RichText::new("Click to select")
                                            .small()
                                            .color(Color32::from_rgb(150, 180, 225)),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| match &validation {
                                        FolderValidation::Valid { label } => {
                                            let text = if auto_detected {
                                                format!("OK: {label} (auto-detected)")
                                            } else {
                                                format!("OK: {label}")
                                            };
                                            ui.label(
                                                RichText::new(text)
                                                    .small()
                                                    .strong()
                                                    .color(Color32::from_rgb(115, 215, 145)),
                                            );
                                        }
                                        FolderValidation::Unconfigured => {
                                            ui.label(
                                                RichText::new("Not configured")
                                                    .small()
                                                    .strong()
                                                    .color(Color32::from_rgb(235, 185, 85)),
                                            );
                                        }
                                        FolderValidation::Invalid { hint } => {
                                            ui.label(
                                                RichText::new(format!("Invalid: {hint}"))
                                                    .small()
                                                    .strong()
                                                    .color(Color32::from_rgb(245, 115, 115)),
                                            );
                                        }
                                    },
                                );
                            });

                            ui.add_space(5.0);
                            let resp = ui.add_sized(
                                Vec2::new(ui.available_width(), 26.0),
                                egui::TextEdit::singleline(&mut self.folder_inputs[idx])
                                    .hint_text("Path to game folder containing tags/"),
                            );
                            if resp.clicked() || resp.has_focus() {
                                inner_interacted = true;
                            }
                            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                apply_now = true;
                            }
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                let browse_btn = ui.add_enabled(
                                    self.picker_rx.is_none(),
                                    egui::Button::new("Browse..."),
                                );
                                if browse_btn.clicked() {
                                    browse_now = true;
                                    inner_interacted = true;
                                }
                                let apply_btn = ui.button("Apply Path");
                                if apply_btn.clicked() {
                                    apply_now = true;
                                    inner_interacted = true;
                                }
                                let clear_btn = ui.button("Clear / Auto-Detect");
                                if clear_btn.clicked() {
                                    clear_now = true;
                                    inner_interacted = true;
                                }

                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Default Preset:")
                                        .small()
                                        .color(Color32::from_gray(175)),
                                );
                                let combo =
                                    egui::ComboBox::from_id_salt(("game_default_preset", idx))
                                        .width(145.0)
                                        .selected_text(current_default.display_name())
                                        .show_ui(ui, |ui| {
                                            ui.label(
                                                RichText::new("Shipped Presets")
                                                    .small()
                                                    .color(Color32::from_gray(150)),
                                            );
                                            for shipped in ShippedPreset::ALL {
                                                let id = PresetId::Shipped(shipped);
                                                if ui
                                                    .selectable_label(
                                                        current_default == id,
                                                        shipped.label(),
                                                    )
                                                    .clicked()
                                                {
                                                    chosen_default = Some(id);
                                                }
                                            }
                                            if !custom_names.is_empty() {
                                                ui.separator();
                                                ui.label(
                                                    RichText::new("Custom Presets")
                                                        .small()
                                                        .color(Color32::from_gray(150)),
                                                );
                                                for name in &custom_names {
                                                    let id = PresetId::Custom(name.clone());
                                                    if ui
                                                        .selectable_label(
                                                            current_default == id,
                                                            name,
                                                        )
                                                        .clicked()
                                                    {
                                                        chosen_default = Some(id);
                                                    }
                                                }
                                            }
                                        });
                                if combo.response.clicked()
                                    || combo.response.hovered()
                                    || combo.inner.is_some()
                                {
                                    inner_interacted = true;
                                }
                            });
                        });
                },
            );

            if let Some(new_default) = chosen_default {
                if new_default != current_default {
                    self.set_game_default_preset(game, new_default);
                }
            } else if card.response.clicked() && !inner_interacted && !is_selected {
                self.select_game(game);
            }
            if apply_now {
                let raw = self.folder_inputs[idx].clone();
                self.apply_folder_path(game, &raw);
            }
            if browse_now {
                let ctx = ui.ctx().clone();
                self.trigger_folder_browse(&ctx, game);
            }
            if clear_now {
                if let Err(e) = self.folders.clear_dir(&self.config_dir, game) {
                    self.error_notice = Some(format!("Failed to clear folder: {e}"));
                } else {
                    self.sync_folder_input(game);
                    self.status_notice = Some(format!(
                        "Reset {} folder to auto-detection",
                        game_short_label(game)
                    ));
                }
            }
            ui.add_space(6.0);
        }
    }

    pub(super) fn render_display_tab(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;

        Self::section_frame(
            ui,
            "Shared Display Settings",
            Some("Applies across Myth II: Soulblighter, The Fallen Lords, and Myth III."),
            |ui| {
                egui::Grid::new("display_shared_grid")
                    .num_columns(2)
                    .spacing([20.0, 8.0])
                    .min_col_width(165.0)
                    .show(ui, |ui| {
                        ui.label("Fullscreen");
                        if ui
                            .checkbox(&mut self.prefs.fullscreen, "Borderless fullscreen window")
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("UI Scale");
                        changed |= enum_combo(
                            ui,
                            "ui_scale",
                            &mut self.prefs.ui_scale,
                            &[
                                UiScalePref::Native,
                                UiScalePref::Pct100,
                                UiScalePref::Pct125,
                                UiScalePref::Pct150,
                                UiScalePref::Pct175,
                                UiScalePref::Pct200,
                                UiScalePref::Pct250,
                                UiScalePref::Pct300,
                                UiScalePref::Fit768p,
                            ],
                            UiScalePref::label,
                        );
                        ui.end_row();

                        let scale_tip = "Renders the 3D scene at this percentage of native resolution while HUD and menus stay crisp at native resolution. Below 100% downscales for higher performance; above 100% supersamples (SSAA) for sharper 3D.";
                        ui.label("3D Resolution Scale").on_hover_text(scale_tip);
                        ui.vertical(|ui| {
                            let slider = egui::Slider::new(
                                &mut self.prefs.resolution_scale_pct,
                                RESOLUTION_SCALE_MIN..=RESOLUTION_SCALE_MAX,
                            )
                            .suffix("%");
                            if ui.add(slider).on_hover_text(scale_tip).changed() {
                                changed = true;
                            }
                            ui.horizontal_wrapped(|ui| {
                                for (pct, label) in [
                                    (50u16, "50%"),
                                    (75, "75%"),
                                    (100, "100% Native"),
                                    (150, "150%"),
                                    (200, "200%"),
                                ] {
                                    let active = self.prefs.resolution_scale_pct == pct;
                                    if ui
                                        .selectable_label(active, label)
                                        .on_hover_text(scale_tip)
                                        .clicked()
                                        && !active
                                    {
                                        self.prefs.resolution_scale_pct = pct;
                                        changed = true;
                                    }
                                }
                            });
                        });
                        ui.end_row();

                        ui.label("UI Filter");
                        changed |= enum_combo(
                            ui,
                            "ui_filter",
                            &mut self.prefs.ui_filter,
                            &[
                                UiFilterPref::Lanczos2,
                                UiFilterPref::Sharp,
                                UiFilterPref::Linear,
                                UiFilterPref::Nearest,
                            ],
                            UiFilterPref::label,
                        );
                        ui.end_row();

                        ui.label("Sprite Filter");
                        changed |= enum_combo(
                            ui,
                            "sprite_filter",
                            &mut self.prefs.sprite_filter,
                            &[
                                SpriteFilterPref::Sharp,
                                SpriteFilterPref::Linear,
                                SpriteFilterPref::Lanczos2,
                                SpriteFilterPref::Nearest,
                            ],
                            SpriteFilterPref::label,
                        );
                        ui.end_row();

                        ui.label("Landscape Sampling");
                        changed |= enum_combo(
                            ui,
                            "sampling",
                            &mut self.prefs.sampling,
                            &[
                                SamplingPref::Software,
                                SamplingPref::Linear,
                                SamplingPref::Bicubic,
                                SamplingPref::Sharp,
                            ],
                            SamplingPref::label,
                        );
                        ui.end_row();

                        ui.label("Real-Time Lighting");
                        if ui
                            .checkbox(
                                &mut self.prefs.lighting,
                                "Enable per-map lighting ([lighting])",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Height Fog");
                        changed |= enum_combo(
                            ui,
                            "fog",
                            &mut self.prefs.fog,
                            &[FogPref::On, FogPref::Engine, FogPref::Off],
                            FogPref::label,
                        );
                        ui.end_row();

                        let water_tip = "Enable enhanced water only on maps that have a [water.map.*] configuration";
                        ui.label("Enhanced Water").on_hover_text(water_tip);
                        changed |= enum_combo_with_tooltip(
                            ui,
                            "enhanced_water",
                            200.0,
                            &mut self.prefs.enhanced_water,
                            &[
                                EnhancedWaterPref::Off,
                                EnhancedWaterPref::DemoMaps,
                                EnhancedWaterPref::AllMaps,
                            ],
                            enhanced_water_label,
                            water_tip,
                        );
                        ui.end_row();

                        let fire_tip = "Sprite-first HDR fire and explosion shader enhancement (--fire: enhanced or off).";
                        ui.label("Enhanced Fire").on_hover_text(fire_tip);
                        changed |= enum_combo_with_tooltip(
                            ui,
                            "enhanced_fire",
                            200.0,
                            &mut self.prefs.fire,
                            &[FirePref::Off, FirePref::Enhanced],
                            FirePref::label,
                            fire_tip,
                        );
                        ui.end_row();

                        ui.label("Detail Textures");
                        if ui
                            .checkbox(
                                &mut self.prefs.detail_textures,
                                "Enable plugin detail textures",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("HD Sprites");
                        if ui
                            .checkbox(
                                &mut self.prefs.hd_sprites,
                                "Enable plugin high-res sprites (d256)",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("VSync");
                        if ui
                            .checkbox(&mut self.prefs.vsync, "Wait for display vertical refresh")
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("FPS Cap");
                        changed |= enum_combo(
                            ui,
                            "fps_cap",
                            &mut self.prefs.fps_cap,
                            &[
                                FpsCapPref::Auto,
                                FpsCapPref::Fps60,
                                FpsCapPref::Fps120,
                                FpsCapPref::Fps144,
                                FpsCapPref::Fps240,
                                FpsCapPref::Off,
                            ],
                            FpsCapPref::label,
                        );
                        ui.end_row();

                        ui.label("10-bit Surface");
                        if ui
                            .checkbox(
                                &mut self.prefs.ten_bit,
                                "Use 10-bit color output when available",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("HDR Output");
                        changed |= enum_combo(
                            ui,
                            "hdr",
                            &mut self.prefs.hdr,
                            &[HdrPref::Auto, HdrPref::On, HdrPref::Off],
                            HdrPref::label,
                        );
                        ui.end_row();
                    });
            },
        );

        ui.add_space(12.0);
        Self::section_frame(
            ui,
            "The Fallen Lords — Display",
            Some("Game-specific options used when launching Myth: The Fallen Lords."),
            |ui| {
                egui::Grid::new("display_tfl_grid")
                    .num_columns(2)
                    .spacing([20.0, 8.0])
                    .min_col_width(165.0)
                    .show(ui, |ui| {
                        ui.label("Detail Shadows");
                        if ui
                            .checkbox(
                                &mut self.prefs.detail_shadows,
                                "Use Myth II detail shadows under units",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Movement Smoothing");
                        if ui
                            .checkbox(
                                &mut self.prefs.tfl_smoothing,
                                "Interpolate camera and objects between 30 Hz ticks",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Sprite Interpolation");
                        if ui
                            .checkbox(
                                &mut self.prefs.tfl_sprite_interpolation,
                                "Draw cached in-between unit animation frames",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Hover Frames");
                        if ui
                            .checkbox(
                                &mut self.prefs.tfl_hover_frames,
                                "Highlight the unit under the cursor (Myth II style)",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();
                    });
            },
        );

        ui.add_space(12.0);
        Self::section_frame(
            ui,
            "Myth III — Display",
            Some("Game-specific options used when launching Myth III: The Wolf Age."),
            |ui| {
                egui::Grid::new("display_m3_grid")
                    .num_columns(2)
                    .spacing([20.0, 8.0])
                    .min_col_width(165.0)
                    .show(ui, |ui| {
                        let ragdoll_tip = "Client-side 6-DOF articulated ragdoll deaths, detached tumbling weapons and shields, and blast physics on corpses. Off by default and in Original; does not affect simulation, replays, or multiplayer.";
                        ui.label("Ragdoll Death Physics").on_hover_text(ragdoll_tip);
                        ui.vertical(|ui| {
                            if ui
                                .checkbox(
                                    &mut self.prefs.m3_ragdolls,
                                    "6-DOF ragdoll deaths, detached gear, and blast physics",
                                )
                                .on_hover_text(ragdoll_tip)
                                .changed()
                            {
                                changed = true;
                            }
                            ui.label(
                                RichText::new(
                                    "Client-side only; off by default and in Original.",
                                )
                                .small()
                                .color(Color32::from_gray(155)),
                            );
                        });
                        ui.end_row();
                    });
            },
        );

        if changed {
            self.on_preferences_edited();
        }
    }

    pub(super) fn render_audio_tab(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;

        Self::section_frame(
            ui,
            "Shared Audio Settings",
            Some("Master output volume, 3D panning, and EAX reverb stored in [sound]."),
            |ui| {
                egui::Grid::new("audio_shared_grid")
                    .num_columns(2)
                    .spacing([20.0, 8.0])
                    .min_col_width(165.0)
                    .show(ui, |ui| {
                        ui.label("Master Volume");
                        ui.horizontal_wrapped(|ui| {
                            let slider =
                                egui::Slider::new(&mut self.prefs.master_volume_pct, 0..=150)
                                    .suffix("%");
                            if ui.add(slider).changed() {
                                changed = true;
                            }
                            if ui.button("Reset").clicked() && self.prefs.master_volume_pct != 100 {
                                self.prefs.master_volume_pct = 100;
                                changed = true;
                            }
                        });
                        ui.end_row();

                        ui.label("3D Sound");
                        if ui
                            .checkbox(
                                &mut self.prefs.sound_3d,
                                "Enable 3D spatial panning and Doppler (Myth II, TFL, Myth III)",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Reverb");
                        ui.add_enabled_ui(self.prefs.sound_3d, |ui| {
                            changed |= enum_combo_with_tooltip(
                                ui,
                                "sound_reverb",
                                220.0,
                                &mut self.prefs.reverb,
                                &[ReverbPref::Auto, ReverbPref::On, ReverbPref::Off],
                                ReverbPref::label,
                                "Auto enables EAX reverb only for indoor/enclosed presets (1..=14, 21), keeping open/outdoor maps dry. On enables full engine EAX reverb (including outdoor presets 15..=20). Off disables reverb while keeping 3D panning. Requires 3D Sound.",
                            );
                        });
                        ui.end_row();
                    });
            },
        );

        ui.add_space(12.0);
        Self::section_frame(
            ui,
            "The Fallen Lords — Audio",
            Some("Controls whether TFL mixes using Myth II 1.8.5 or TFL 1.5 sound rules."),
            |ui| {
                egui::Grid::new("audio_tfl_grid")
                    .num_columns(2)
                    .spacing([20.0, 8.0])
                    .min_col_width(165.0)
                    .show(ui, |ui| {
                        ui.label("Sound Rules");
                        changed |= enum_combo(
                            ui,
                            "tfl_sound_rules",
                            &mut self.prefs.tfl_sound_rules,
                            &[TflSoundRulesPref::Myth2, TflSoundRulesPref::Tfl],
                            TflSoundRulesPref::label,
                        );
                        ui.end_row();
                    });
            },
        );

        if changed {
            self.on_preferences_edited();
        }
    }

    pub(super) fn render_interface_tab(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;

        Self::section_frame(
            ui,
            "Shared Interface Settings",
            Some("Windowed HUD and cutscene scaling options in [interface]."),
            |ui| {
                egui::Grid::new("iface_shared_grid")
                    .num_columns(2)
                    .spacing([20.0, 8.0])
                    .min_col_width(165.0)
                    .show(ui, |ui| {
                        ui.label("Control Bar");
                        if ui
                            .checkbox(
                                &mut self.prefs.control_bar,
                                "Show bottom control bar in game",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Cutscene Filter");
                        changed |= enum_combo(
                            ui,
                            "cutscene_filter",
                            &mut self.prefs.cutscene_filter,
                            &[
                                CutsceneFilterPref::Fsr1,
                                CutsceneFilterPref::Sharp,
                                CutsceneFilterPref::Lanczos2,
                                CutsceneFilterPref::Linear,
                                CutsceneFilterPref::Nearest,
                            ],
                            CutsceneFilterPref::label,
                        );
                        ui.end_row();
                    });
            },
        );

        ui.add_space(12.0);
        let menu_art_choices = {
            let installed = self.installed_interface_plugins();
            menu_art_options(&installed, &self.prefs.menu_art)
        };
        Self::section_frame(
            ui,
            "Myth II: Soulblighter — Interface",
            Some("Menu artwork and HD cutscene playback options for Myth II."),
            |ui| {
                egui::Grid::new("iface_m2_grid")
                    .num_columns(2)
                    .spacing([20.0, 8.0])
                    .min_col_width(165.0)
                    .show(ui, |ui| {
                        ui.label("Menu Art");
                        egui::ComboBox::from_id_salt("menu_art")
                            .width(240.0)
                            .selected_text(self.prefs.menu_art.label())
                            .show_ui(ui, |ui| {
                                for option in &menu_art_choices {
                                    if ui
                                        .selectable_value(
                                            &mut self.prefs.menu_art,
                                            option.clone(),
                                            option.label(),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                        ui.end_row();

                        ui.label("HD Cutscenes");
                        if ui
                            .checkbox(
                                &mut self.prefs.cutscene_hd,
                                "Play upscaled HD cutscenes when installed",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();
                    });
            },
        );

        ui.add_space(12.0);
        Self::section_frame(
            ui,
            "The Fallen Lords — Interface",
            Some("Status bar layout and unit selection rules for Myth: The Fallen Lords."),
            |ui| {
                egui::Grid::new("iface_tfl_grid")
                    .num_columns(2)
                    .spacing([20.0, 8.0])
                    .min_col_width(165.0)
                    .show(ui, |ui| {
                        ui.label("Status Bar");
                        changed |= enum_combo(
                            ui,
                            "tfl_status_bar",
                            &mut self.prefs.tfl_status_bar,
                            &[TflStatusBarPref::Original, TflStatusBarPref::FitWidth],
                            TflStatusBarPref::label,
                        );
                        ui.end_row();

                        ui.label("Selection Rules");
                        changed |= enum_combo(
                            ui,
                            "tfl_selection",
                            &mut self.prefs.tfl_selection,
                            &[TflSelectionPref::Myth2, TflSelectionPref::Tfl],
                            TflSelectionPref::label,
                        );
                        ui.end_row();
                    });
            },
        );

        if changed {
            self.on_preferences_edited();
        }
    }
}
