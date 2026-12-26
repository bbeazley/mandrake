use egui::RichText;
use mandrake_common::desktop::open_url;
use mandrake_render::{AO_RADIUS_MAX, AO_RADIUS_MIN, AO_STRENGTH_MAX, AO_STRENGTH_MIN, AoQuality};
use mandrake_view::water::WaterColorMode;

use crate::app::{BallisticApp, M2LandscapePickTarget, PendingAction, badge};
use crate::m2_studio::preset::{
    M2PresetFogMode, M2PresetState, NIGHT_BRIGHTNESS_MAX, NIGHT_BRIGHTNESS_MIN, PresetSeverity,
};
use crate::theme::BallisticPalette;

fn render_landscape_override_picker(
    ui: &mut egui::Ui,
    id_salt: &str,
    label: &str,
    tag_slot: &mut Option<String>,
    file_slot: &mut Option<String>,
    preset_changed: &mut bool,
    browse_clicked: &mut bool,
) {
    let mode_id = ui.make_persistent_id((id_salt, "landscape_mode"));
    let stored_mode = ui.ctx().data(|d| d.get_temp::<u8>(mode_id)).unwrap_or(0);
    let mut active_mode = if tag_slot.is_some() {
        1u8
    } else if file_slot.is_some() {
        2u8
    } else {
        stored_mode
    };

    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        if ui.selectable_label(active_mode == 0, "Stock").clicked() {
            if tag_slot.take().is_some() | file_slot.take().is_some() {
                *preset_changed = true;
            }
            active_mode = 0;
        }
        if ui
            .selectable_label(active_mode == 1, "Tag (.256)")
            .on_hover_text("Swap terrain colormap from a .256 tag in active archives/packs")
            .clicked()
        {
            if file_slot.take().is_some() {
                *preset_changed = true;
            }
            active_mode = 1;
        }
        if ui
            .selectable_label(active_mode == 2, "File (.256)")
            .on_hover_text("Swap terrain colormap from a relative .256 sidecar file")
            .clicked()
        {
            if tag_slot.take().is_some() {
                *preset_changed = true;
            }
            active_mode = 2;
        }
    });

    match active_mode {
        1 => {
            let mut tag_buf = tag_slot.clone().unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label("Tag ID");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut tag_buf)
                        .char_limit(4)
                        .desired_width(68.0)
                        .hint_text("4CC"),
                );
                if resp.changed() {
                    *file_slot = None;
                    *tag_slot = (!tag_buf.is_empty()).then_some(tag_buf);
                    *preset_changed = true;
                }
                if ui
                    .add_enabled(tag_slot.is_some(), egui::Button::new("Clear").small())
                    .clicked()
                {
                    *tag_slot = None;
                    active_mode = 0;
                    *preset_changed = true;
                }
            });
        }
        2 => {
            let mut file_buf = file_slot.clone().unwrap_or_default();
            ui.horizontal(|ui| {
                let text_w = (ui.available_width() - 108.0).max(90.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut file_buf)
                        .desired_width(text_w)
                        .hint_text("colormaps/map.256"),
                );
                if resp.changed() {
                    *tag_slot = None;
                    *file_slot = (!file_buf.is_empty()).then_some(file_buf);
                    *preset_changed = true;
                }
                if ui.small_button("Browse...").clicked() {
                    *browse_clicked = true;
                }
                if ui
                    .add_enabled(file_slot.is_some(), egui::Button::new("Clear").small())
                    .clicked()
                {
                    *file_slot = None;
                    active_mode = 0;
                    *preset_changed = true;
                }
            });
        }
        _ => {}
    }

    ui.ctx().data_mut(|d| d.insert_temp(mode_id, active_mode));
}

impl BallisticApp {
    pub(crate) fn render_m2_preset_studio_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let palette = BallisticPalette::for_ui(ui);
        let mut preset_changed = false;
        let mut client_preview_changed = false;
        let mut browse_landscape: Option<M2LandscapePickTarget> = None;
        let mut open_homepage_err: Option<String> = None;
        let mut do_embed_in_plugin = false;
        let mut do_load_embedded = false;
        let has_embedded_tag = self
            .m2_studio
            .plugin_project
            .find_embedded_preset_tag()
            .is_some();

        ui.horizontal(|ui| {
            ui.heading("Preset Studio");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let report = self.m2_studio.preset_report.as_ref();
                let (errs, warns) = report.map_or((0, 0), |r| (r.error_count(), r.warning_count()));
                let (text, bg) = if errs > 0 {
                    (format!("Invalid ({errs}E)"), palette.badge_invalid_bg)
                } else if warns > 0 {
                    (format!("Valid ({warns}W)"), palette.badge_unconfigured_bg)
                } else {
                    ("Valid (Strict)".to_owned(), palette.badge_valid_bg)
                };
                badge(ui, &text, bg, palette.badge_text);
            });
        });

        ui.horizontal_wrapped(|ui| {
            let map_id = self
                .m2_studio
                .selected_map
                .unwrap_or(self.m2_studio.preset.mesh_id);
            let plugin = self.m2_studio.preset.plugin.clone();
            if ui.small_button("Golden Hour").clicked() {
                let author = self.m2_studio.preset.author.clone();
                let checksums = self.m2_studio.preset.checksums.clone();
                let mut next = M2PresetState::golden_hour_preset(map_id, &plugin);
                next.author = author;
                next.checksums = checksums;
                self.m2_studio.preset = next;
                preset_changed = true;
            }
            if ui.small_button("Night Ambience").clicked() {
                let author = self.m2_studio.preset.author.clone();
                let checksums = self.m2_studio.preset.checksums.clone();
                let mut next = M2PresetState::night_preset(map_id, &plugin);
                next.author = author;
                next.checksums = checksums;
                self.m2_studio.preset = next;
                preset_changed = true;
            }
            if ui.small_button("Reset").clicked() {
                self.m2_studio.preset = M2PresetState::new_for_map(map_id, &plugin);
                preset_changed = true;
            }
        });
        ui.separator();

        egui::ScrollArea::vertical()
            .id_salt("m2_preset_studio_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let p = &mut self.m2_studio.preset;

                egui::CollapsingHeader::new(RichText::new("Metadata & Scope").strong())
                    .default_open(false)
                    .show(ui, |ui| {
                        egui::Grid::new("m2_preset_meta_grid")
                            .num_columns(2)
                            .spacing([8.0, 4.0])
                            .show(ui, |ui| {
                                ui.label("Author");
                                preset_changed |= ui.text_edit_singleline(&mut p.author).changed();
                                ui.end_row();

                                ui.label("Plugin");
                                preset_changed |= ui.text_edit_singleline(&mut p.plugin).changed();
                                ui.end_row();

                                ui.label("Version");
                                preset_changed |= ui.text_edit_singleline(&mut p.version).changed();
                                ui.end_row();

                                ui.label("Homepage");
                                ui.horizontal(|ui| {
                                    let w = (ui.available_width() - 48.0).max(80.0);
                                    preset_changed |= ui
                                        .add(
                                            egui::TextEdit::singleline(&mut p.homepage)
                                                .desired_width(w)
                                                .hint_text("https://..."),
                                        )
                                        .changed();
                                    let has_url = !p.homepage.trim().is_empty();
                                    if ui
                                        .add_enabled(has_url, egui::Button::new("Open").small())
                                        .clicked()
                                        && let Err(err) = open_url(p.homepage.trim())
                                    {
                                        open_homepage_err = Some(err);
                                    }
                                });
                                ui.end_row();

                                ui.label("Notes");
                                preset_changed |= ui.text_edit_singleline(&mut p.notes).changed();
                                ui.end_row();
                            });
                    });

                egui::CollapsingHeader::new(RichText::new("Directional Sun & Shadows").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        preset_changed |= ui
                            .checkbox(&mut p.sun_enabled, "Enable Directional Sun")
                            .changed();
                        ui.add_enabled_ui(p.sun_enabled, |ui| {
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.sun_elevation, 3.0..=89.0)
                                        .text("Elevation"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.sun_azimuth, -180.0..=180.0)
                                        .text("Azimuth"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.sun_intensity, 0.0..=3.0)
                                        .text("Intensity"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.sun_shadow_strength, 0.0..=1.0)
                                        .text("Shadows"),
                                )
                                .changed();
                            ui.horizontal(|ui| {
                                let mut softness = p.effective_sun_softness();
                                if ui
                                    .add(
                                        egui::Slider::new(&mut softness, 0.0..=3.0)
                                            .text("Softness"),
                                    )
                                    .changed()
                                {
                                    p.sun_softness = Some(softness.clamp(0.0, 3.0));
                                    preset_changed = true;
                                }
                                if ui
                                    .add_enabled(
                                        p.sun_softness.is_some(),
                                        egui::Button::new("Auto").small(),
                                    )
                                    .on_hover_text(
                                        "Clear per-map sun_softness override and inherit default",
                                    )
                                    .clicked()
                                {
                                    p.sun_softness = None;
                                    preset_changed = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("Sun Color");
                                preset_changed |=
                                    ui.color_edit_button_rgb(&mut p.sun_color).changed();
                            });
                        });
                    });

                egui::CollapsingHeader::new(RichText::new("Lighting & Night Ambience").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        if ui
                            .checkbox(&mut p.lighting_enabled, "Enable Custom Ambient")
                            .changed()
                        {
                            p.preserve_zero_darkness = false;
                            preset_changed = true;
                        }
                        preset_changed |= ui
                            .checkbox(&mut p.dynamic_point_lights, "Dynamic Point Lights")
                            .changed();
                        ui.add_enabled_ui(p.lighting_enabled, |ui| {
                            preset_changed |= ui
                                .add(egui::Slider::new(&mut p.darkness, 0.0..=1.0).text("Darkness"))
                                .changed();
                            ui.horizontal(|ui| {
                                ui.label("Ambient");
                                preset_changed |=
                                    ui.color_edit_button_rgb(&mut p.ambient_color).changed();
                            });
                        });
                        if ui
                            .add(
                                egui::Slider::new(&mut p.light_intensity, 0.0..=10.0)
                                    .text("Light Intensity"),
                            )
                            .changed()
                        {
                            p.has_light_intensity_override = true;
                            preset_changed = true;
                        }

                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label("Neutral Shading")
                                .on_hover_text("Desaturate baked mesh landscape dark/light tint colors");
                            let inherited = if p.default_neutral_landscape_shading == Some(true) {
                                "Auto (On)"
                            } else {
                                "Auto (Off)"
                            };
                            for (val, lbl) in [
                                (None, inherited),
                                (Some(true), "On"),
                                (Some(false), "Off"),
                            ] {
                                if ui
                                    .selectable_label(p.neutral_landscape_shading == val, lbl)
                                    .clicked()
                                    && p.neutral_landscape_shading != val
                                {
                                    p.neutral_landscape_shading = val;
                                    preset_changed = true;
                                }
                            }
                        });

                        let mut browse_light = false;
                        render_landscape_override_picker(
                            ui,
                            "m2_lighting_landscape",
                            "Colormap",
                            &mut p.lighting_landscape_tag,
                            &mut p.lighting_landscape_file,
                            &mut preset_changed,
                            &mut browse_light,
                        );
                        if browse_light {
                            browse_landscape = Some(M2LandscapePickTarget::Lighting);
                        }
                    });

                egui::CollapsingHeader::new(RichText::new("Height Fog").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Mode");
                            egui::ComboBox::from_id_salt("m2_fog_mode")
                                .selected_text(p.fog_mode.label())
                                .show_ui(ui, |ui| {
                                    for mode in M2PresetFogMode::ALL {
                                        if ui
                                            .selectable_value(&mut p.fog_mode, mode, mode.label())
                                            .changed()
                                        {
                                            p.has_fog_override =
                                                mode == M2PresetFogMode::HeightFog;
                                            preset_changed = true;
                                        }
                                    }
                                });
                        });
                        if p.fog_mode == M2PresetFogMode::HeightFog {
                            preset_changed |= ui
                                .checkbox(&mut p.has_fog_override, "Emit [fog.map] Override")
                                .changed();
                        }
                        ui.add_enabled_ui(p.fog_mode == M2PresetFogMode::HeightFog, |ui| {
                            let mut fog_param_changed = false;
                            fog_param_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_opacity, 0.0..=0.999)
                                        .text("Opacity"),
                                )
                                .changed();
                            fog_param_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_falloff, 0.02..=2.0)
                                        .text("Falloff"),
                                )
                                .changed();
                            fog_param_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_base, -8.0..=16.0)
                                        .text("Base Height"),
                                )
                                .changed();
                            fog_param_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_patchiness, 0.0..=1.0)
                                        .text("Patchiness"),
                                )
                                .changed();
                            fog_param_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_patch_size, 0.5..=24.0)
                                        .text("Patch Size"),
                                )
                                .changed();
                            fog_param_changed |= ui
                                .add(egui::Slider::new(&mut p.fog_speed, -2.0..=2.0).text("Speed"))
                                .changed();
                            fog_param_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_coverage, 0.0..=1.0)
                                        .text("Coverage"),
                                )
                                .changed();
                            fog_param_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_softness, 0.02..=1.0)
                                        .text("Softness"),
                                )
                                .changed();
                            ui.horizontal(|ui| {
                                fog_param_changed |= ui
                                    .checkbox(&mut p.fog_use_custom_color, "Custom Color")
                                    .changed();
                                if p.fog_use_custom_color {
                                    fog_param_changed |=
                                        ui.color_edit_button_rgb(&mut p.fog_color).changed();
                                }
                            });
                            if fog_param_changed {
                                p.has_fog_override = true;
                                preset_changed = true;
                            }
                        });
                    });

                egui::CollapsingHeader::new(RichText::new("Enhanced Water").strong())
                    .default_open(false)
                    .show(ui, |ui| {
                        preset_changed |= ui
                            .checkbox(&mut p.water_enabled, "Enable Enhanced Water")
                            .changed();

                        let mut browse_water = false;
                        render_landscape_override_picker(
                            ui,
                            "m2_water_landscape",
                            "Riverbed",
                            &mut p.water_landscape_tag,
                            &mut p.water_landscape_file,
                            &mut preset_changed,
                            &mut browse_water,
                        );
                        if browse_water {
                            browse_landscape = Some(M2LandscapePickTarget::Water);
                        }
                        ui.separator();

                        ui.add_enabled_ui(p.water_enabled, |ui| {
                            preset_changed |= ui
                                .checkbox(&mut p.water.physical, "Physical Optics")
                                .changed();
                            ui.horizontal(|ui| {
                                ui.label("Color Mode");
                                for (mode, label) in [
                                    (WaterColorMode::Map, "Map"),
                                    (WaterColorMode::Color, "Color"),
                                ] {
                                    if ui
                                        .selectable_label(p.water.color_mode == mode, label)
                                        .clicked()
                                    {
                                        p.water.color_mode = mode;
                                        preset_changed = true;
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("Water Tint");
                                preset_changed |=
                                    ui.color_edit_button_rgb(&mut p.water.water_color).changed();
                            });
                            if p.water.physical {
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut p.water.turbidity, 0.0..=2.0)
                                            .text("Turbidity"),
                                    )
                                    .changed();
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut p.water.subsurface_scattering,
                                            0.0..=1.5,
                                        )
                                        .text("Subsurface"),
                                    )
                                    .changed();
                                preset_changed |= ui
                                    .checkbox(&mut p.water.caustics, "Shallow Caustics")
                                    .changed();
                                if p.water.caustics {
                                    preset_changed |= ui
                                        .add(
                                            egui::Slider::new(
                                                &mut p.water.caustics_strength,
                                                0.0..=1.5,
                                            )
                                            .text("Caustics"),
                                        )
                                        .changed();
                                }
                            } else {
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut p.water.shallow_tint, 0.0..=1.0)
                                            .text("Shallow Tint"),
                                    )
                                    .changed();
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut p.water.deep_max, 0.0..=1.0)
                                            .text("Deep Max"),
                                    )
                                    .changed();
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut p.water.surface_opacity, 0.0..=1.0)
                                            .text("Surface Opacity"),
                                    )
                                    .changed();
                            }
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.water.specular, 0.0..=3.0)
                                        .text("Specular"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.water.reflection_strength, 0.0..=1.5)
                                        .text("Reflections"),
                                )
                                .changed();
                            if p.water.physical {
                                preset_changed |= ui
                                    .checkbox(&mut p.water.ssr, "Terrain Reflections (SSR)")
                                    .changed();
                                if p.water.ssr {
                                    preset_changed |= ui
                                        .add(
                                            egui::Slider::new(&mut p.water.ssr_strength, 0.0..=2.0)
                                                .text("SSR Strength"),
                                        )
                                        .changed();
                                }
                            }
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.water.shore_swash, 0.0..=1.5)
                                        .text("Shore Swash"),
                                )
                                .changed();
                            preset_changed |= ui
                                .checkbox(&mut p.water.foam, "Surf & Wake Foam")
                                .changed();
                            if p.water.foam {
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut p.water.foam_strength, 0.0..=2.0)
                                            .text("Foam Strength"),
                                    )
                                    .changed();
                            }
                            preset_changed |= ui
                                .checkbox(&mut p.water.flow, "Channel Flow Advection")
                                .changed();
                            if p.water.flow {
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut p.water.flow_speed, 0.0..=1.5)
                                            .text("Flow Speed"),
                                    )
                                    .changed();
                            }
                            preset_changed |= ui
                                .checkbox(&mut p.water.wind_ripples, "Wind Waves (FFT)")
                                .changed();
                            if p.water.wind_ripples {
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut p.water.choppiness, 0.0..=2.0)
                                            .text("Choppiness"),
                                    )
                                    .changed();
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut p.water.swell_height, 0.0..=0.8)
                                            .text("Swell Height (m)"),
                                    )
                                    .changed();
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut p.water.swell_wavelength,
                                            3.0..=30.0,
                                        )
                                        .text("Swell Wavelength (m)"),
                                    )
                                    .changed();
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut p.water.swell_steepness, 0.0..=1.0)
                                            .text("Swell Steepness"),
                                    )
                                    .changed();
                                preset_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut p.water.shore_waves, 0.0..=1.0)
                                            .text("Shore-Concentric Waves"),
                                    )
                                    .changed();
                            }
                            preset_changed |= ui
                                .checkbox(&mut p.water.ripples, "Surface Ripples")
                                .changed();
                            preset_changed |= ui
                                .checkbox(&mut p.water.wet_sand, "Wet Shoreline Sand")
                                .changed();
                        });
                    });

                egui::CollapsingHeader::new(
                    RichText::new("Client Preview Settings (mandrake.toml)").strong(),
                )
                .default_open(false)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(
                            "Viewport & Test-in-Mandrake display settings (mandrake.toml [display], not exported to *.preset.toml).",
                        )
                        .small()
                        .color(palette.muted_text),
                    );
                    ui.add_space(2.0);
                    ui.add_enabled_ui(p.lighting_enabled, |ui| {
                        let mut nb = i32::from(p.night_brightness);
                        if ui
                            .add(
                                egui::Slider::new(
                                    &mut nb,
                                    i32::from(NIGHT_BRIGHTNESS_MIN)
                                        ..=i32::from(NIGHT_BRIGHTNESS_MAX),
                                )
                                .text("Night %"),
                            )
                            .changed()
                        {
                            p.night_brightness = nb as i16;
                            client_preview_changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("GTAO Quality");
                        for q in [AoQuality::Off, AoQuality::Low, AoQuality::High] {
                            if ui.selectable_label(p.ao_quality == q, q.as_str()).clicked() {
                                p.ao_quality = q;
                                client_preview_changed = true;
                            }
                        }
                    });
                    ui.add_enabled_ui(p.ao_quality.is_enabled(), |ui| {
                        client_preview_changed |= ui
                            .add(
                                egui::Slider::new(&mut p.ao_radius, AO_RADIUS_MIN..=AO_RADIUS_MAX)
                                    .text("AO Radius"),
                            )
                            .changed();
                        client_preview_changed |= ui
                            .add(
                                egui::Slider::new(
                                    &mut p.ao_strength,
                                    AO_STRENGTH_MIN..=AO_STRENGTH_MAX,
                                )
                                .text("AO Strength"),
                            )
                            .changed();
                    });
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Copy TOML").clicked() {
                        let toml = self.m2_studio.preset.to_preset_toml();
                        ctx.copy_text(toml);
                        self.status_message = "Copied *.preset.toml to clipboard".to_owned();
                    }
                    if ui.button("Export *.preset.toml...").clicked() {
                        self.trigger_save_m2_preset(&ctx);
                    }
                    let embed_lbl = if has_embedded_tag {
                        "Update Plugin Preset"
                    } else {
                        "Embed in Plugin"
                    };
                    if ui
                        .button(embed_lbl)
                        .on_hover_text(
                            "Embed or update `mandrake.preset.toml` as a `text` tag inside the active Myth II .tag plugin (`landscape_tag` only; `landscape_file` is rejected)",
                        )
                        .clicked()
                    {
                        do_embed_in_plugin = true;
                    }
                    if has_embedded_tag
                        && ui
                            .button("Load Plugin Preset")
                            .on_hover_text(
                                "Load the embedded `mandrake.preset.toml` text tag from the active Myth II plugin",
                            )
                            .clicked()
                    {
                        do_load_embedded = true;
                    }
                });

                if let Some(report) = &self.m2_studio.preset_report
                    && !report.diagnostics.is_empty()
                {
                    ui.add_space(4.0);
                    egui::CollapsingHeader::new(
                        RichText::new(format!(
                            "Strict Diagnostics ({}E / {}W)",
                            report.error_count(),
                            report.warning_count()
                        ))
                        .color(if report.error_count() > 0 {
                            palette.status_error_text
                        } else {
                            palette.status_warn_text
                        }),
                    )
                    .default_open(
                        self.m2_studio.preset_diagnostics_open || report.error_count() > 0,
                    )
                    .show(ui, |ui| {
                        for d in &report.diagnostics {
                            let c = match d.severity {
                                PresetSeverity::Error => palette.status_error_text,
                                PresetSeverity::Warning => palette.status_warn_text,
                            };
                            let line = d.line.map_or(String::new(), |l| format!("L{l}: "));
                            ui.label(
                                RichText::new(format!("{line}{}", d.message))
                                    .small()
                                    .color(c),
                            );
                        }
                    });
                }
            });

        if let Some(err) = open_homepage_err {
            self.error_banner = Some(err);
        }
        if let Some(target) = browse_landscape {
            self.trigger_pick_m2_landscape_file(&ctx, target);
        }
        if preset_changed {
            self.m2_studio.preset.dirty = true;
            self.m2_studio.preset_report = Some(self.m2_studio.preset.validate());
            self.sync_m2_viewport_preset();
        } else if client_preview_changed {
            self.sync_m2_viewport_preset();
        }
        if do_embed_in_plugin {
            let _ = self.embed_m2_preset_in_plugin();
        }
        if do_load_embedded {
            self.request_guarded_action(PendingAction::M2LoadEmbeddedPreset, &ctx);
        }
    }
}
