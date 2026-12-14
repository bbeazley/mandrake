use std::collections::HashSet;

use super::*;

use crate::m2_studio::catalog::{M2Catalog, M2PluginProject, M2TagOrigin, group_label};
use crate::m2_studio::linter::{
    M2LintCategory, M2LintReport, M2LintSeverity, M2LintTarget, lint_m2_mesh,
};
use crate::m2_studio::preset::{
    M2PresetFogMode, M2PresetState, NIGHT_BRIGHTNESS_MAX, NIGHT_BRIGHTNESS_MIN, PresetSeverity,
    PresetValidationReport, build_m2_play_command,
};
use crate::m2_studio::tag_editor::{
    M2TagEditorSession, inspect_m2_summary, render_m2_tag_editor_ui,
};
use crate::theme::EditorGame;
use mandrake_render::{AO_RADIUS_MAX, AO_RADIUS_MIN, AO_STRENGTH_MAX, AO_STRENGTH_MIN, AoQuality};
use mandrake_tag::MeshTag;
use mandrake_view::water::WaterColorMode;

#[derive(Clone, Debug)]
pub struct M2OpenTab {
    pub key: TagKey,
    pub name: String,
    pub origin: M2TagOrigin,
    pub byte_len: usize,
    pub summary_lines: Vec<(&'static str, String)>,
}

pub struct M2StudioAppState {
    pub catalog: Option<M2Catalog>,
    pub catalog_error: Option<String>,
    pub active_plugins: Vec<String>,
    pub plugin_project: M2PluginProject,
    pub plugin_revision: u64,
    pub search_query: String,
    pub project_search: String,
    pub selected_map: Option<FourCC>,
    pub selected_catalog_tag: Option<TagKey>,
    pub selected_marker: Option<usize>,
    pub open_tabs: Vec<M2OpenTab>,
    pub active_tab: Option<usize>,
    pub tag_editors: HashMap<TagKey, M2TagEditorSession>,
    pub preset: M2PresetState,
    pub preset_report: Option<PresetValidationReport>,
    pub lint_report: Option<M2LintReport>,
    pub lint_filter: Option<M2LintSeverity>,
    pub show_linter_drawer: bool,
    pub show_preset_studio: bool,
    pub preset_diagnostics_open: bool,
}

impl Default for M2StudioAppState {
    fn default() -> Self {
        let preset = M2PresetState::default();
        let report = preset.validate();
        Self {
            catalog: None,
            catalog_error: None,
            active_plugins: Vec::new(),
            plugin_project: M2PluginProject::new_empty(),
            plugin_revision: 1,
            search_query: String::new(),
            project_search: String::new(),
            selected_map: None,
            selected_catalog_tag: None,
            selected_marker: None,
            open_tabs: Vec::new(),
            active_tab: None,
            tag_editors: HashMap::new(),
            preset,
            preset_report: Some(report),
            lint_report: None,
            lint_filter: None,
            show_linter_drawer: false,
            show_preset_studio: true,
            preset_diagnostics_open: false,
        }
    }
}

impl BallisticApp {
    pub fn editor_game(&self) -> EditorGame {
        self.editor_game
    }

    pub fn m2_studio(&self) -> &M2StudioAppState {
        &self.m2_studio
    }

    pub fn m2_studio_mut(&mut self) -> &mut M2StudioAppState {
        &mut self.m2_studio
    }

    pub fn set_editor_game(&mut self, game: EditorGame) {
        self.set_editor_game_internal(game, true);
    }

    pub(super) fn set_editor_game_internal(&mut self, game: EditorGame, persist: bool) {
        if self.editor_game == game
            && (game == EditorGame::Myth3 || self.m2_studio.catalog.is_some())
        {
            return;
        }
        self.editor_game = game;
        self.viewport.invalidate();
        match game {
            EditorGame::Myth2 => {
                if self.myth2_dir.is_none() {
                    self.myth2_dir = discover_myth2_dir();
                }
                if let Some(dir) = self.myth2_dir.clone() {
                    self.reload_m2_catalog(&dir);
                } else {
                    self.m2_studio.catalog = None;
                    self.m2_studio.catalog_error = Some(
                        "Myth II data folder not found. Select a Myth II folder to load archives."
                            .to_owned(),
                    );
                    self.status_message =
                        "Myth II Mode active (select Myth II folder to begin)".to_owned();
                }
            }
            EditorGame::Myth3 => {
                self.status_message = "Switched to Myth III workspace".to_owned();
            }
        }
        if persist {
            self.save_ballistic_state();
        }
    }

    pub(super) fn reload_m2_catalog(&mut self, dir: &Path) {
        match M2Catalog::open(dir, &self.m2_studio.active_plugins) {
            Ok(catalog) => {
                let map_count = catalog.maps().len();
                let tag_count = catalog.entries().len();
                self.m2_studio.catalog_error = None;
                self.m2_studio.catalog = Some(catalog);
                self.status_message = format!(
                    "Loaded Myth II archive: {tag_count} tags, {map_count} maps from {}",
                    dir.display()
                );
                let first_map = self.m2_studio.catalog.as_ref().and_then(|c| {
                    c.merged_maps(&self.m2_studio.plugin_project)
                        .first()
                        .map(|m| m.id)
                });
                let target_map = self
                    .m2_studio
                    .selected_map
                    .filter(|&id| {
                        self.m2_studio.catalog.as_ref().is_some_and(|c| {
                            c.tag_exists(&self.m2_studio.plugin_project, b"mesh", id)
                        })
                    })
                    .or(first_map);
                if let Some(map_id) = target_map {
                    self.open_m2_map(map_id);
                }
            }
            Err(err) => {
                self.m2_studio.catalog = None;
                self.m2_studio.catalog_error = Some(format!("{err}"));
                self.error_banner = Some(format!("Myth II load error: {err}"));
            }
        }
    }

    pub fn open_m2_map(&mut self, mesh_id: FourCC) {
        self.m2_studio.selected_map = Some(mesh_id);
        self.m2_studio.active_tab = None;
        self.m2_studio.selected_marker = None;

        if self.m2_studio.preset.mesh_id != mesh_id {
            let preserve_settings = !self.m2_studio.preset.dirty;
            let default_plugin = self.default_plugin_name_for_map(mesh_id);
            if preserve_settings {
                let author = self.m2_studio.preset.author.clone();
                let mut next = M2PresetState::new_for_map(mesh_id, &default_plugin);
                next.author = author;
                if let Some(ck) = self.plugin_checksum_for_map(mesh_id) {
                    next.checksums = vec![ck];
                }
                self.m2_studio.preset = next;
            } else {
                self.m2_studio.preset.mesh_id = mesh_id;
                if self.m2_studio.preset.plugin.trim().is_empty() {
                    self.m2_studio.preset.plugin = default_plugin;
                }
            }
            self.m2_studio.preset_report = Some(self.m2_studio.preset.validate());
        }

        self.viewport.ensure_m2_mesh_loaded(
            self.m2_studio.catalog.as_ref(),
            &self.m2_studio.plugin_project,
            mesh_id,
            self.m2_studio.plugin_revision,
            &self.m2_studio.preset,
        );
        self.refresh_m2_lint();
        self.viewport
            .update_m2_selection_overlay(&HashSet::new(), AxisMode::Local);
    }

    fn default_plugin_name_for_map(&self, mesh_id: FourCC) -> String {
        if let Some(cat) = &self.m2_studio.catalog
            && let Some(entry) = cat.get(TagKey::new(FourCC(*b"mesh"), mesh_id))
            && let M2TagOrigin::Plugin(name) = &entry.origin
        {
            return name.clone();
        }
        if !self.m2_studio.plugin_project.tags.is_empty()
            && !self.m2_studio.plugin_project.name.trim().is_empty()
        {
            return self.m2_studio.plugin_project.name.clone();
        }
        "Stock / Custom Plugin".to_owned()
    }

    fn plugin_checksum_for_map(&self, mesh_id: FourCC) -> Option<u32> {
        let cat = self.m2_studio.catalog.as_ref()?;
        let entry = cat.get(TagKey::new(FourCC(*b"mesh"), mesh_id))?;
        let M2TagOrigin::Plugin(name) = &entry.origin else {
            return None;
        };
        cat.installed_plugins()
            .iter()
            .find(|p| {
                p.plugin_name.eq_ignore_ascii_case(name) || p.file_name.eq_ignore_ascii_case(name)
            })
            .map(|p| p.checksum)
    }

    pub fn refresh_m2_lint(&mut self) {
        let Some(mesh_id) = self.m2_studio.selected_map else {
            self.m2_studio.lint_report = None;
            return;
        };
        let Some(cat) = self.m2_studio.catalog.as_ref() else {
            return;
        };
        let key = TagKey::new(FourCC(*b"mesh"), mesh_id);
        let Ok((_, _, raw_bytes)) = cat.resolve_tag_data(&self.m2_studio.plugin_project, key)
        else {
            return;
        };
        let Ok(mut parsed) = MeshTag::from_bytes(&raw_bytes) else {
            return;
        };
        parsed.mesh_id = mesh_id;
        self.m2_studio.lint_report = Some(lint_m2_mesh(
            &parsed,
            &raw_bytes,
            cat,
            &self.m2_studio.plugin_project,
        ));
    }

    pub fn open_m2_tag_tab(&mut self, key: TagKey) {
        self.m2_studio.selected_catalog_tag = Some(key);
        if let Some(pos) = self.m2_studio.open_tabs.iter().position(|t| t.key == key) {
            self.m2_studio.active_tab = Some(pos);
            return;
        }
        let resolved = if let Some(tag) = self.m2_studio.plugin_project.get_tag(key) {
            Some((
                tag.header.name_as_str().into_owned(),
                M2TagOrigin::Project,
                tag.data.clone(),
            ))
        } else if let Some(cat) = &self.m2_studio.catalog
            && let Ok((hdr, origin, data)) = cat.read_tag_data(key)
        {
            Some((hdr.name_as_str().into_owned(), origin, data))
        } else {
            None
        };

        let Some((name, origin, data)) = resolved else {
            self.error_banner = Some(format!("Myth II tag {key} not found"));
            return;
        };

        let summary_lines = inspect_m2_summary(key.group, key.id, &data);
        if let Ok(Some(session)) = M2TagEditorSession::from_bytes(key.group, key.id, &data) {
            self.m2_studio.tag_editors.insert(key, session);
        }
        self.m2_studio.open_tabs.push(M2OpenTab {
            key,
            name,
            origin,
            byte_len: data.len(),
            summary_lines,
        });
        self.m2_studio.active_tab = Some(self.m2_studio.open_tabs.len() - 1);
    }

    pub fn copy_m2_tag_to_project(&mut self, key: TagKey) {
        let Some(cat) = &self.m2_studio.catalog else {
            return;
        };
        if let Err(err) = self.m2_studio.plugin_project.copy_from_catalog(cat, key) {
            self.error_banner = Some(format!("Failed copying {key} to active plugin: {err}"));
            return;
        }
        self.m2_studio.plugin_revision = self.m2_studio.plugin_revision.wrapping_add(1);
        if let Some(tab) = self.m2_studio.open_tabs.iter_mut().find(|t| t.key == key) {
            tab.origin = M2TagOrigin::Project;
        }
        self.status_message = format!("Copied {key} to active Myth II plugin");
    }

    pub(super) fn apply_m2_tag_editor_to_project(&mut self, key: TagKey) {
        let Some(editor) = self.m2_studio.tag_editors.get_mut(&key) else {
            return;
        };
        let bytes = match editor.serialize_bytes() {
            Ok(b) => b,
            Err(err) => {
                self.error_banner = Some(format!("Failed encoding {key}: {err}"));
                return;
            }
        };
        editor.dirty = false;
        let header = if let Some(tag) = self.m2_studio.plugin_project.get_tag(key) {
            tag.header.clone()
        } else if let Some(cat) = &self.m2_studio.catalog
            && let Some(entry) = cat.get(key)
        {
            entry.header.clone()
        } else {
            self.error_banner = Some(format!("Missing tag header for {key}"));
            return;
        };
        let summary_lines = inspect_m2_summary(key.group, key.id, &bytes);
        let len = bytes.len();
        self.m2_studio.plugin_project.upsert_tag(header, bytes);
        self.m2_studio.plugin_revision = self.m2_studio.plugin_revision.wrapping_add(1);
        if let Some(tab) = self.m2_studio.open_tabs.iter_mut().find(|t| t.key == key) {
            tab.origin = M2TagOrigin::Project;
            tab.byte_len = len;
            tab.summary_lines = summary_lines;
        }
        if let Some(mesh_id) = self.m2_studio.selected_map {
            self.viewport.ensure_m2_mesh_loaded(
                self.m2_studio.catalog.as_ref(),
                &self.m2_studio.plugin_project,
                mesh_id,
                self.m2_studio.plugin_revision,
                &self.m2_studio.preset,
            );
            self.refresh_m2_lint();
        }
        self.status_message = format!("Applied changes to {key} in active Myth II plugin");
    }

    pub(super) fn render_game_switcher(&mut self, ui: &mut egui::Ui) {
        let palette = BallisticPalette::for_ui(ui);
        for game in EditorGame::ALL {
            let selected = self.editor_game == game;
            let btn = if selected {
                egui::Button::new(
                    RichText::new(game.label())
                        .small()
                        .strong()
                        .color(palette.primary_btn_text),
                )
                .fill(palette.primary_btn_bg)
            } else {
                egui::Button::new(RichText::new(game.label()).small())
            };
            if ui
                .add(btn)
                .on_hover_text(format!("Switch workspace to {}", game.full_name()))
                .clicked()
                && !selected
            {
                self.set_editor_game(game);
            }
        }
    }

    pub(super) fn trigger_open_m2_plugin(&mut self, ctx: &egui::Context) {
        let start = self
            .m2_studio
            .plugin_project
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.myth2_dir.as_ref().map(|d| d.join("plugins")));
        self.spawn_picker(ctx, move || {
            PickerRequest::OpenM2Plugin(pick_open_file(
                "Open Myth II Plugin (.tag)",
                start.as_deref(),
                "Myth II Plugin",
                "tag",
            ))
        });
    }

    pub(super) fn trigger_save_m2_plugin(&mut self, ctx: &egui::Context, save_as: bool) {
        if !save_as && self.m2_studio.plugin_project.path.is_some() {
            match self.m2_studio.plugin_project.save() {
                Ok(crc) => {
                    self.error_banner = None;
                    self.status_message = format!(
                        "Saved Myth II plugin (checksum 0x{crc:08x}) to {}",
                        self.m2_studio
                            .plugin_project
                            .path
                            .as_deref()
                            .map_or_else(String::new, |p| p.display().to_string())
                    );
                }
                Err(err) => {
                    self.error_banner = Some(format!("Failed saving Myth II plugin: {err}"));
                }
            }
            return;
        }
        let start = self
            .m2_studio
            .plugin_project
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.myth2_dir.as_ref().map(|d| d.join("plugins")));
        self.spawn_picker(ctx, move || {
            PickerRequest::SaveM2Plugin(pick_save_file(
                "Save Myth II Plugin (.tag)",
                start.as_deref(),
                "custom_plugin.tag",
                "Myth II Plugin",
                "tag",
            ))
        });
    }

    pub(super) fn trigger_open_m2_preset(&mut self, ctx: &egui::Context) {
        let start = self
            .m2_studio
            .preset
            .loaded_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.config_dir.as_ref().map(|d| d.join("presets")));
        self.spawn_picker(ctx, move || {
            PickerRequest::OpenM2Preset(pick_open_file(
                "Load Preset Sidecar (*.preset.toml)",
                start.as_deref(),
                "Mandrake Preset",
                "toml",
            ))
        });
    }

    pub(super) fn trigger_save_m2_preset(&mut self, ctx: &egui::Context) {
        let start = self
            .m2_studio
            .preset
            .loaded_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.config_dir.as_ref().map(|d| d.join("presets")));
        let default_name = format!(
            "{}.preset.toml",
            self.m2_studio.preset.normalized_mesh_key()
        );
        self.spawn_picker(ctx, move || {
            PickerRequest::SaveM2Preset(pick_save_file(
                "Export Mandrake Preset (*.preset.toml)",
                start.as_deref(),
                &default_name,
                "Mandrake Preset",
                "toml",
            ))
        });
    }

    pub(super) fn launch_m2_test_in_mandrake(&mut self, ctx: &egui::Context) {
        let Some(dir) = self.myth2_dir.clone() else {
            self.error_banner = Some("Select a Myth II folder first".to_owned());
            return;
        };
        let Some(mesh_id) = self.m2_studio.selected_map else {
            self.error_banner = Some("Select a Myth II map (mesh) first".to_owned());
            return;
        };

        let mut plugins = self.m2_studio.active_plugins.clone();
        let mut temp_file: Option<PathBuf> = None;

        // If the user has unsaved/custom project tags, stage them into plugins so Mandrake can load them.
        if !self.m2_studio.plugin_project.tags.is_empty() {
            let preview_name = "_ballistic_m2_studio_preview.tag";
            let preview_path = dir.join("plugins").join(preview_name);
            if let Ok((bytes, _)) = self.m2_studio.plugin_project.serialize_bytes()
                && mandrake_common::desktop::write_replacing(&preview_path, &bytes).is_ok()
            {
                plugins.push(preview_name.to_owned());
                temp_file = Some(preview_path);
            }
        }

        let mut cmd = build_m2_play_command(
            &self.mandrake_bin,
            &dir,
            mesh_id,
            &plugins,
            &self.m2_studio.preset,
        );

        // Stage a temporary --conf TOML so directional sun, shadow strength, and water tuning are applied in Mandrake.
        let stage_dir = std::env::temp_dir().join("mandrake_ballistic_m2_preview");
        let stage_conf = stage_dir.join("mandrake.toml");
        if std::fs::create_dir_all(&stage_dir).is_ok() {
            let preview_toml = self.m2_studio.preset.serialize_canonical_toml();
            if mandrake_common::desktop::write_replacing(&stage_conf, preview_toml.as_bytes())
                .is_ok()
            {
                cmd.args.push(std::ffi::OsString::from("--conf"));
                cmd.args.push(stage_conf.into_os_string());
            }
        }

        let cmd_display = cmd.display_command();
        let (tx, rx) = mpsc::channel();
        let repaint_ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = run_mandrake_blocking(&cmd);
            let _ = tx.send(res);
            repaint_ctx.request_repaint();
        });
        self.running = Some(RunningMandrake {
            rx,
            command_display: cmd_display,
            temp_plugin: temp_file,
        });
        self.status_message = format!("Launched Mandrake for Myth II map '{mesh_id}'");
    }

    pub(super) fn render_m2_toolbar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let palette = BallisticPalette::for_ui(ui);
        ui.horizontal_wrapped(|ui| {
            self.render_game_switcher(ui);
            ui.separator();

            if ui.button("Open .tag...").clicked() {
                self.trigger_open_m2_plugin(&ctx);
            }
            let save_lbl = if self.m2_studio.plugin_project.dirty {
                "Save .tag *"
            } else {
                "Save .tag"
            };
            if ui.button(save_lbl).clicked() {
                self.trigger_save_m2_plugin(&ctx, false);
            }
            if ui.button("Save As...").clicked() {
                self.trigger_save_m2_plugin(&ctx, true);
            }
            ui.separator();

            if ui.button("Load Preset...").clicked() {
                self.trigger_open_m2_preset(&ctx);
            }
            if ui.button("Export Preset...").clicked() {
                self.trigger_save_m2_preset(&ctx);
            }
            ui.separator();

            let can_run = self.myth2_dir.is_some()
                && self.m2_studio.selected_map.is_some()
                && self.running.is_none();
            let run_lbl = if self.running.is_some() {
                "Running Mandrake...".to_owned()
            } else if let Some(id) = self.m2_studio.selected_map {
                format!("Test '{id}' in Mandrake")
            } else {
                "Test in Mandrake".to_owned()
            };
            let (fill, fg) = if can_run {
                (palette.run_btn_bg, palette.run_btn_text)
            } else {
                (palette.run_btn_disabled_bg, palette.run_btn_disabled_text)
            };
            if ui
                .add_enabled(
                    can_run,
                    egui::Button::new(RichText::new(run_lbl).strong().color(fg)).fill(fill),
                )
                .clicked()
            {
                self.launch_m2_test_in_mandrake(&ctx);
            }

            ui.separator();
            ui.toggle_value(&mut self.show_all_tags_panel, "Tag Browser");
            ui.toggle_value(&mut self.m2_studio.show_preset_studio, "Preset Studio");

            let (errs, warns) = self
                .m2_studio
                .lint_report
                .as_ref()
                .map_or((0, 0), |r| (r.error_count(), r.warning_count()));
            let lint_lbl = if errs > 0 || warns > 0 {
                format!("Map Linter ({errs}E/{warns}W)")
            } else {
                "Map Linter".to_owned()
            };
            ui.toggle_value(&mut self.m2_studio.show_linter_drawer, lint_lbl);

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Select Myth II Folder...").clicked() {
                    self.trigger_pick_myth2_folder(&ctx);
                }
                if let Some(cat) = &self.m2_studio.catalog {
                    badge(
                        ui,
                        &format!("Myth II ({} maps)", cat.maps().len()),
                        palette.badge_valid_bg,
                        palette.badge_text,
                    );
                } else {
                    badge(
                        ui,
                        "No Myth II Folder",
                        palette.badge_unconfigured_bg,
                        palette.badge_text,
                    );
                }
            });
        });
    }

    pub(super) fn render_m2_catalog_panel(&mut self, ui: &mut egui::Ui) {
        let palette = BallisticPalette::for_ui(ui);
        ui.heading("Myth II Catalog");
        ui.add_space(4.0);

        let panel_w = ui.available_width();
        ui.horizontal(|ui| {
            let text_w = (panel_w - 64.0).max(80.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.m2_studio.search_query)
                    .hint_text("Search maps, tags, 4CC...")
                    .desired_width(text_w),
            );
            if ui
                .add_enabled(
                    !self.m2_studio.search_query.is_empty(),
                    egui::Button::new("Clear"),
                )
                .clicked()
            {
                self.m2_studio.search_query.clear();
            }
        });
        ui.add_space(4.0);

        if self.m2_studio.catalog.is_none() {
            ui.label(
                RichText::new("Select a Myth II folder to load archives (`small install`, `large install`, plugins).")
                    .color(palette.muted_text),
            );
            return;
        }

        // Plugins checklist
        let mut toggled_plugin: Option<String> = None;
        if let Some(cat) = &self.m2_studio.catalog {
            let installed = cat.installed_plugins().to_vec();
            if !installed.is_empty() {
                egui::CollapsingHeader::new(
                    RichText::new(format!(
                        "Plugins ({} / {})",
                        self.m2_studio.active_plugins.len(),
                        installed.len()
                    ))
                    .strong(),
                )
                .id_salt("m2_plugins_list")
                .default_open(false)
                .show(ui, |ui| {
                    for info in &installed {
                        let mut active = self
                            .m2_studio
                            .active_plugins
                            .iter()
                            .any(|n| n.eq_ignore_ascii_case(&info.file_name));
                        if ui
                            .checkbox(&mut active, &info.plugin_name)
                            .on_hover_text(format!("{} (0x{:08x})", info.file_name, info.checksum))
                            .changed()
                        {
                            toggled_plugin = Some(info.file_name.clone());
                        }
                    }
                });
            }
        }
        if let Some(file_name) = toggled_plugin {
            if let Some(pos) = self
                .m2_studio
                .active_plugins
                .iter()
                .position(|n| n.eq_ignore_ascii_case(&file_name))
            {
                self.m2_studio.active_plugins.remove(pos);
            } else {
                self.m2_studio.active_plugins.push(file_name);
            }
            if let Some(dir) = self.myth2_dir.clone() {
                self.reload_m2_catalog(&dir);
            }
        }

        ui.separator();

        let needle = self.m2_studio.search_query.trim().to_ascii_lowercase();
        let mut click_map: Option<FourCC> = None;
        let mut click_open_tag: Option<TagKey> = None;
        let mut click_copy_tag: Option<TagKey> = None;
        let mut click_remove_proj: Option<TagKey> = None;

        egui::ScrollArea::vertical()
            .id_salt("m2_catalog_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);

                if let Some(cat) = &self.m2_studio.catalog {
                    let maps = cat.merged_maps(&self.m2_studio.plugin_project);
                    let filtered_maps: Vec<_> = maps
                        .iter()
                        .filter(|m| {
                            needle.is_empty()
                                || m.display_name.to_ascii_lowercase().contains(&needle)
                                || m.internal_name.to_ascii_lowercase().contains(&needle)
                                || m.id.as_str().to_ascii_lowercase().contains(&needle)
                        })
                        .collect();

                    egui::CollapsingHeader::new(
                        RichText::new(format!("Maps ({})", filtered_maps.len())).strong(),
                    )
                    .id_salt("m2_maps_header")
                    .default_open(true)
                    .show(ui, |ui| {
                        for m in filtered_maps {
                            let selected = self.m2_studio.selected_map == Some(m.id);
                            let label = format!("[{}] {}", m.id, m.display_name);
                            let resp = ui.selectable_label(selected, label);
                            if resp.clicked() {
                                click_map = Some(m.id);
                            }
                            resp.context_menu(|ui| {
                                let mesh_key = TagKey::new(FourCC(*b"mesh"), m.id);
                                if ui.button("Open in 3D Viewport").clicked() {
                                    click_map = Some(m.id);
                                    ui.close();
                                }
                                if ui.button("Edit Mesh Tag...").clicked() {
                                    click_open_tag = Some(mesh_key);
                                    ui.close();
                                }
                                if ui.button("Copy to Active Plugin").clicked() {
                                    click_copy_tag = Some(mesh_key);
                                    ui.close();
                                }
                            });
                        }
                    });

                    ui.add_space(4.0);
                    let proj_tags = &self.m2_studio.plugin_project.tags;
                    egui::CollapsingHeader::new(
                        RichText::new(format!("Active Plugin Tags ({})", proj_tags.len())).strong(),
                    )
                    .id_salt("m2_proj_tags_header")
                    .default_open(!proj_tags.is_empty())
                    .show(ui, |ui| {
                        if proj_tags.is_empty() {
                            ui.label(
                                RichText::new(
                                    "No overridden tags yet. Copy any catalog tag to edit.",
                                )
                                .small()
                                .color(palette.muted_text),
                            );
                        } else {
                            for t in proj_tags {
                                let key = TagKey::new(t.header.tag_type, t.header.tag_id);
                                let name = t.header.name_as_str();
                                let sel = self.m2_studio.selected_catalog_tag == Some(key);
                                ui.horizontal(|ui| {
                                    let resp = ui.selectable_label(
                                        sel,
                                        format!("[{}:{}] {}", key.group, key.id, name),
                                    );
                                    if resp.clicked() {
                                        click_open_tag = Some(key);
                                    }
                                    resp.context_menu(|ui| {
                                        if ui.button("Edit Tag").clicked() {
                                            click_open_tag = Some(key);
                                            ui.close();
                                        }
                                        if ui.button("Remove from Plugin").clicked() {
                                            click_remove_proj = Some(key);
                                            ui.close();
                                        }
                                    });
                                });
                            }
                        }
                    });

                    ui.add_space(4.0);
                    let merged = cat.merged_entries(&self.m2_studio.plugin_project);
                    let mut by_group: std::collections::BTreeMap<
                        [u8; 4],
                        Vec<(TagKey, String, M2TagOrigin)>,
                    > = std::collections::BTreeMap::new();
                    for (key, name, origin, _size) in merged {
                        if !needle.is_empty()
                            && !name.to_ascii_lowercase().contains(&needle)
                            && !key.id.as_str().to_ascii_lowercase().contains(&needle)
                            && !key.group.as_str().to_ascii_lowercase().contains(&needle)
                        {
                            continue;
                        }
                        by_group
                            .entry(key.group.0)
                            .or_default()
                            .push((key, name, origin));
                    }

                    let auto_open = !needle.is_empty();
                    for (code, items) in by_group {
                        let group = FourCC(code);
                        egui::CollapsingHeader::new(
                            RichText::new(format!(
                                "{} — {} ({})",
                                group.as_str(),
                                group_label(group),
                                items.len()
                            ))
                            .strong(),
                        )
                        .id_salt(("m2_cat_group", code))
                        .default_open(auto_open)
                        .show(ui, |ui| {
                            for (key, name, origin) in items.iter().take(400) {
                                let sel = self.m2_studio.selected_catalog_tag == Some(*key);
                                ui.horizontal(|ui| {
                                    let resp =
                                        ui.selectable_label(sel, format!("[{}] {}", key.id, name));
                                    if resp.clicked() {
                                        click_open_tag = Some(*key);
                                    }
                                    resp.context_menu(|ui| {
                                        if ui.button("Inspect / Edit").clicked() {
                                            click_open_tag = Some(*key);
                                            ui.close();
                                        }
                                        if origin.is_read_only()
                                            && ui.button("Copy to Active Plugin").clicked()
                                        {
                                            click_copy_tag = Some(*key);
                                            ui.close();
                                        }
                                        if key.group == FourCC(*b"mesh")
                                            && ui.button("View in 3D").clicked()
                                        {
                                            click_map = Some(key.id);
                                            ui.close();
                                        }
                                    });
                                });
                            }
                            if items.len() > 400 {
                                ui.label(
                                    RichText::new(format!(
                                        "... and {} more (narrow search filter)",
                                        items.len() - 400
                                    ))
                                    .small()
                                    .color(palette.muted_text),
                                );
                            }
                        });
                    }
                }
            });

        if let Some(map_id) = click_map {
            self.open_m2_map(map_id);
        }
        if let Some(key) = click_open_tag {
            self.open_m2_tag_tab(key);
        }
        if let Some(key) = click_copy_tag {
            self.copy_m2_tag_to_project(key);
        }
        if let Some(key) = click_remove_proj
            && self.m2_studio.plugin_project.remove_tag(key)
        {
            self.m2_studio.plugin_revision = self.m2_studio.plugin_revision.wrapping_add(1);
            if let Some(map_id) = self.m2_studio.selected_map {
                self.open_m2_map(map_id);
            }
        }
    }

    pub(super) fn render_m2_preset_studio_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let palette = BallisticPalette::for_ui(ui);
        let mut preset_changed = false;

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
                                ui.label("Sun Color");
                                preset_changed |=
                                    ui.color_edit_button_rgb(&mut p.sun_color).changed();
                            });
                        });
                    });

                egui::CollapsingHeader::new(RichText::new("Lighting & Night Ambience").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        preset_changed |= ui
                            .checkbox(&mut p.lighting_enabled, "Enable Custom Ambient")
                            .changed();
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
                                preset_changed = true;
                            }
                        });
                        preset_changed |= ui
                            .add(
                                egui::Slider::new(&mut p.light_intensity, 0.0..=10.0)
                                    .text("Light Intensity"),
                            )
                            .changed();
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
                                            preset_changed = true;
                                        }
                                    }
                                });
                        });
                        ui.add_enabled_ui(p.fog_mode == M2PresetFogMode::HeightFog, |ui| {
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_opacity, 0.0..=0.999)
                                        .text("Opacity"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_falloff, 0.02..=2.0)
                                        .text("Falloff"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_base, -8.0..=16.0)
                                        .text("Base Height"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_patchiness, 0.0..=1.0)
                                        .text("Patchiness"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_patch_size, 0.5..=24.0)
                                        .text("Patch Size"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(egui::Slider::new(&mut p.fog_speed, -2.0..=2.0).text("Speed"))
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_coverage, 0.0..=1.0)
                                        .text("Coverage"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.fog_softness, 0.02..=1.0)
                                        .text("Softness"),
                                )
                                .changed();
                            ui.horizontal(|ui| {
                                preset_changed |= ui
                                    .checkbox(&mut p.fog_use_custom_color, "Custom Color")
                                    .changed();
                                if p.fog_use_custom_color {
                                    preset_changed |=
                                        ui.color_edit_button_rgb(&mut p.fog_color).changed();
                                }
                            });
                        });
                    });

                egui::CollapsingHeader::new(RichText::new("Enhanced Water").strong())
                    .default_open(false)
                    .show(ui, |ui| {
                        preset_changed |= ui
                            .checkbox(&mut p.water_enabled, "Enable Enhanced Water")
                            .changed();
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
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(&mut p.water.shore_swash, 0.0..=1.5)
                                        .text("Shore Swash"),
                                )
                                .changed();
                            preset_changed |= ui
                                .checkbox(&mut p.water.wind_ripples, "Wind Waves (FFT)")
                                .changed();
                            preset_changed |= ui
                                .checkbox(&mut p.water.ripples, "Surface Ripples")
                                .changed();
                            preset_changed |= ui
                                .checkbox(&mut p.water.wet_sand, "Wet Shoreline Sand")
                                .changed();
                        });
                    });

                egui::CollapsingHeader::new(RichText::new("Ambient Occlusion (GTAO)").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Quality");
                            for q in [AoQuality::Off, AoQuality::Low, AoQuality::High] {
                                if ui.selectable_label(p.ao_quality == q, q.as_str()).clicked() {
                                    p.ao_quality = q;
                                    preset_changed = true;
                                }
                            }
                        });
                        ui.add_enabled_ui(p.ao_quality.is_enabled(), |ui| {
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut p.ao_radius,
                                        AO_RADIUS_MIN..=AO_RADIUS_MAX,
                                    )
                                    .text("Radius"),
                                )
                                .changed();
                            preset_changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut p.ao_strength,
                                        AO_STRENGTH_MIN..=AO_STRENGTH_MAX,
                                    )
                                    .text("Strength"),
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

        if preset_changed {
            self.m2_studio.preset.dirty = true;
            self.m2_studio.preset_report = Some(self.m2_studio.preset.validate());
            self.viewport.sync_m2_preset(&self.m2_studio.preset);
        }
    }

    pub(super) fn render_m2_central_workspace(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let palette = BallisticPalette::for_ui(ui);

        if let Some(err) = self.error_banner.clone() {
            egui::Frame::new()
                .fill(palette.error_banner_bg)
                .stroke(Stroke::new(1.0, palette.error_banner_border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&err)
                                .strong()
                                .color(palette.error_banner_text),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Dismiss").clicked() {
                                self.error_banner = None;
                            }
                        });
                    });
                });
            ui.add_space(6.0);
        }

        if self.m2_studio.catalog.is_none() && self.m2_studio.open_tabs.is_empty() {
            ui.add_space(16.0);
            ui.heading("Mandrake Ballistic — Myth II Studio");
            ui.label(
                RichText::new(
                    "Real-Time Myth II 3D Viewport, Live Preset Studio, Tag Tooling & Map Linter",
                )
                .color(palette.secondary_text),
            );
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(palette.card_bg)
                .stroke(Stroke::new(1.0, palette.card_border))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.label(RichText::new("Myth II Data Folder").strong());
                    let dir_str = self
                        .myth2_dir
                        .as_deref()
                        .map_or_else(|| "Not configured".to_owned(), |p| p.display().to_string());
                    ui.label(RichText::new(dir_str).monospace());
                    if let Some(err) = &self.m2_studio.catalog_error {
                        ui.label(RichText::new(err).color(palette.status_error_text));
                    }
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Select Myth II Folder...").clicked() {
                            self.trigger_pick_myth2_folder(&ctx);
                        }
                        if ui.button("Open Plugin (.tag)...").clicked() {
                            self.trigger_open_m2_plugin(&ctx);
                        }
                    });
                });
            return;
        }

        // Tab strip: pinned 3D Viewport + open tag inspector/editor tabs
        let mut close_tab: Option<usize> = None;
        ui.horizontal_wrapped(|ui| {
            let vp_label = match self.m2_studio.selected_map {
                Some(id) => format!("3D Viewport: [{id}]"),
                None => "3D Viewport".to_owned(),
            };
            if ui
                .selectable_label(self.m2_studio.active_tab.is_none(), vp_label)
                .clicked()
            {
                self.m2_studio.active_tab = None;
            }
            for (idx, tab) in self.m2_studio.open_tabs.iter().enumerate() {
                ui.separator();
                let is_active = self.m2_studio.active_tab == Some(idx);
                let dirty_mark = self
                    .m2_studio
                    .tag_editors
                    .get(&tab.key)
                    .is_some_and(|e| e.dirty);
                let title = if dirty_mark {
                    format!("[{}:{}] {} *", tab.key.group, tab.key.id, tab.name)
                } else {
                    format!("[{}:{}] {}", tab.key.group, tab.key.id, tab.name)
                };
                if ui.selectable_label(is_active, title).clicked() {
                    self.m2_studio.active_tab = Some(idx);
                }
                if ui.small_button("x").clicked() {
                    close_tab = Some(idx);
                }
            }
        });
        ui.separator();

        if let Some(idx) = close_tab {
            let removed = self.m2_studio.open_tabs.remove(idx);
            self.m2_studio.tag_editors.remove(&removed.key);
            if let Some(active) = self.m2_studio.active_tab {
                if active == idx {
                    self.m2_studio.active_tab = None;
                } else if active > idx {
                    self.m2_studio.active_tab = Some(active - 1);
                }
            }
        }

        if let Some(tab_idx) = self.m2_studio.active_tab
            && let Some(tab) = self.m2_studio.open_tabs.get(tab_idx).cloned()
        {
            self.render_m2_tag_tab(ui, &tab);
            return;
        }

        // 3D Viewport Workspace
        let Some(mesh_id) = self.m2_studio.selected_map else {
            ui.label(
                RichText::new("Select a map from the Myth II Tag Browser on the left.")
                    .color(palette.muted_text),
            );
            return;
        };

        self.viewport.ensure_m2_mesh_loaded(
            self.m2_studio.catalog.as_ref(),
            &self.m2_studio.plugin_project,
            mesh_id,
            self.m2_studio.plugin_revision,
            &self.m2_studio.preset,
        );

        let map_name = self
            .m2_studio
            .catalog
            .as_ref()
            .and_then(|c| c.map_name_for(mesh_id))
            .unwrap_or("Myth II Map")
            .to_owned();
        let map_key = TagKey::new(FourCC(*b"mesh"), mesh_id);
        let in_project = self.m2_studio.plugin_project.contains(map_key);

        ui.horizontal_wrapped(|ui| {
            ui.heading(format!("{mesh_id} — {map_name}"));
            if in_project {
                badge(
                    ui,
                    "Active Plugin",
                    palette.origin_color(&TagOrigin::Project),
                    palette.badge_text,
                );
            } else {
                if ui.small_button("Copy to Plugin").clicked() {
                    self.copy_m2_tag_to_project(map_key);
                }
            }
            if ui.small_button("Edit Mesh Tag").clicked() {
                self.open_m2_tag_tab(map_key);
            }
            if ui.small_button("Re-Lint Map").clicked() {
                self.refresh_m2_lint();
                self.m2_studio.show_linter_drawer = true;
            }
        });

        self.viewport.render_toolbar(ui);

        if self.viewport.options.show_terrain_type {
            MeshViewport::render_toolbar_legend(ui);
        }

        if let Some(sel_idx) = self.m2_studio.selected_marker
            && let Some((marker_id, palette_tag, focus_pos)) =
                self.viewport.m2_scene().and_then(|s| {
                    s.mesh().markers.get(sel_idx).map(|m| {
                        (
                            m.marker_id,
                            s.mesh().palette_for_marker(m).map(|p| p.tag_id),
                            s.marker_world_pos(sel_idx),
                        )
                    })
                })
        {
            ui.horizontal_wrapped(|ui| {
                badge(
                    ui,
                    &format!("Marker #{sel_idx} (id={marker_id})"),
                    palette.meta_badge_bg,
                    palette.meta_badge_text,
                );
                if let Some(ptag) = palette_tag {
                    ui.label(RichText::new(format!("Tag: {ptag}")).monospace().small());
                }
                if let Some(pos) = focus_pos
                    && ui.small_button("Focus").clicked()
                {
                    self.viewport.focus_world_point(pos, Some(16.0));
                }
                if ui.small_button("Clear Sel").clicked() {
                    self.m2_studio.selected_marker = None;
                    self.viewport
                        .update_m2_selection_overlay(&HashSet::new(), AxisMode::Local);
                }
            });
        }

        // Linter bottom drawer space reservation
        if self.m2_studio.show_linter_drawer {
            let drawer_h = (ui.available_height() * 0.30).clamp(130.0, 240.0);
            let canvas_h = (ui.available_height() - drawer_h - 10.0).max(120.0);
            ui.allocate_ui(Vec2::new(ui.available_width(), canvas_h), |ui| {
                self.render_m2_canvas_with_pick(ui);
            });
            ui.separator();
            ui.allocate_ui(Vec2::new(ui.available_width(), drawer_h), |ui| {
                self.render_m2_linter_drawer(ui);
            });
        } else {
            self.render_m2_canvas_with_pick(ui);
        }
    }

    fn render_m2_canvas_with_pick(&mut self, ui: &mut egui::Ui) {
        let allow_kbd = self.modal.is_none();
        if let Some((rect, resp)) = self
            .viewport
            .render_canvas_interactive(ui, allow_kbd, None, None)
        {
            let alt = ui.ctx().input(|i| i.modifiers.alt);
            if resp.clicked()
                && !alt
                && let Some(pos) = resp.interact_pointer_pos()
                && rect.contains(pos)
                && let Some(scene) = self.viewport.m2_scene()
                && let Some(picked) = scene.pick_marker(
                    &self.viewport.camera,
                    [pos.x - rect.min.x, pos.y - rect.min.y],
                    [rect.width(), rect.height()],
                )
            {
                self.m2_studio.selected_marker = Some(picked.marker_index);
                let mut set = HashSet::new();
                set.insert(picked.marker_index);
                self.viewport
                    .update_m2_selection_overlay(&set, AxisMode::Local);
                self.status_message = format!(
                    "Selected marker #{} (id={}, type={})",
                    picked.marker_index, picked.marker_id, picked.marker_type
                );
            }
        }
    }

    fn render_m2_tag_tab(&mut self, ui: &mut egui::Ui, tab: &M2OpenTab) {
        let palette = BallisticPalette::for_ui(ui);
        let mut do_copy = false;
        let mut do_apply = false;
        let mut do_undo = false;
        let mut do_redo = false;

        ui.horizontal_wrapped(|ui| {
            ui.heading(format!("{} — {}", tab.key, tab.name));
            badge(
                ui,
                &tab.origin.display_label(),
                palette.meta_badge_bg,
                palette.meta_badge_text,
            );
            badge(
                ui,
                &format_bytes(tab.byte_len),
                palette.meta_badge_bg,
                palette.meta_badge_text,
            );
            if tab.origin.is_read_only() && ui.small_button("Copy to Active Plugin").clicked() {
                do_copy = true;
            }
            if let Some(editor) = self.m2_studio.tag_editors.get(&tab.key) {
                if ui
                    .add_enabled(editor.can_undo(), egui::Button::new("Undo"))
                    .clicked()
                {
                    do_undo = true;
                }
                if ui
                    .add_enabled(editor.can_redo(), egui::Button::new("Redo"))
                    .clicked()
                {
                    do_redo = true;
                }
                if ui
                    .add_enabled(
                        editor.dirty || tab.origin.is_read_only(),
                        egui::Button::new(
                            RichText::new("Apply to Active Plugin")
                                .strong()
                                .color(palette.primary_btn_text),
                        )
                        .fill(palette.primary_btn_bg),
                    )
                    .clicked()
                {
                    do_apply = true;
                }
            }
        });
        ui.separator();

        if do_undo && let Some(ed) = self.m2_studio.tag_editors.get_mut(&tab.key) {
            ed.undo();
        }
        if do_redo && let Some(ed) = self.m2_studio.tag_editors.get_mut(&tab.key) {
            ed.redo();
        }
        if do_copy {
            self.copy_m2_tag_to_project(tab.key);
        }

        egui::ScrollArea::vertical()
            .id_salt(("m2_tag_editor_scroll", tab.key.group.0, tab.key.id.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(ed) = self.m2_studio.tag_editors.get_mut(&tab.key) {
                    render_m2_tag_editor_ui(ui, ed, tab.origin.is_read_only());
                } else {
                    egui::Frame::new()
                        .fill(palette.card_bg)
                        .stroke(Stroke::new(1.0, palette.card_border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            egui::Grid::new(("m2_sum_grid", tab.key.group.0, tab.key.id.0))
                                .num_columns(2)
                                .spacing([16.0, 6.0])
                                .striped(true)
                                .show(ui, |ui| {
                                    for (k, v) in &tab.summary_lines {
                                        ui.label(RichText::new(*k).color(palette.secondary_text));
                                        ui.label(RichText::new(v).monospace());
                                        ui.end_row();
                                    }
                                });
                        });
                }
            });

        if do_apply {
            self.apply_m2_tag_editor_to_project(tab.key);
        }
    }

    fn render_m2_linter_drawer(&mut self, ui: &mut egui::Ui) {
        let palette = BallisticPalette::for_ui(ui);
        let mut focus_target: Option<(Option<[f32; 3]>, M2LintTarget)> = None;
        let mut open_mesh_tab = false;

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Myth II Map Linter").strong());
            if let Some(report) = &self.m2_studio.lint_report {
                ui.label(
                    RichText::new(format!(
                        "{} Error(s)  |  {} Warning(s)  |  {} Info",
                        report.error_count(),
                        report.warning_count(),
                        report.info_count()
                    ))
                    .small()
                    .color(palette.secondary_text),
                );
            }
            ui.separator();
            for (opt, lbl) in [
                (None, "All"),
                (Some(M2LintSeverity::Error), "Errors"),
                (Some(M2LintSeverity::Warning), "Warnings"),
                (Some(M2LintSeverity::Info), "Info"),
            ] {
                if ui
                    .selectable_label(self.m2_studio.lint_filter == opt, lbl)
                    .clicked()
                {
                    self.m2_studio.lint_filter = opt;
                }
            }
            if ui.small_button("Refresh").clicked() {
                self.refresh_m2_lint();
            }
        });
        ui.separator();

        egui::ScrollArea::vertical()
            .id_salt("m2_linter_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let Some(report) = &self.m2_studio.lint_report else {
                    ui.label("No lint report generated yet.");
                    return;
                };
                if report.issues.is_empty() {
                    ui.label(
                        RichText::new("No problems found in Myth II mesh.")
                            .color(palette.status_ok_text),
                    );
                    return;
                }
                for issue in &report.issues {
                    if let Some(filter) = self.m2_studio.lint_filter
                        && issue.severity != filter
                    {
                        continue;
                    }
                    let sev_col = match issue.severity {
                        M2LintSeverity::Error => palette.status_error_text,
                        M2LintSeverity::Warning => palette.status_warn_text,
                        M2LintSeverity::Info => palette.secondary_text,
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(issue.severity.short_label())
                                .strong()
                                .color(sev_col),
                        );
                        ui.label(
                            RichText::new(format!("[{}]", issue.category.label()))
                                .small()
                                .color(palette.muted_text),
                        );
                        if ui
                            .selectable_label(
                                false,
                                format!("{}: {}", issue.target.label(), issue.message),
                            )
                            .clicked()
                        {
                            focus_target = Some((issue.focus_world, issue.target));
                            if matches!(
                                issue.category,
                                M2LintCategory::TagRefs | M2LintCategory::Palettes
                            ) && issue.focus_world.is_none()
                            {
                                open_mesh_tab = true;
                            }
                        }
                    });
                }
            });

        if let Some((focus_world, target)) = focus_target {
            if let Some(world) = focus_world {
                self.viewport.focus_world_point(world, Some(16.0));
            }
            if let M2LintTarget::Marker(idx) = target {
                self.m2_studio.selected_marker = Some(idx);
                let mut set = HashSet::new();
                set.insert(idx);
                self.viewport
                    .update_m2_selection_overlay(&set, AxisMode::Local);
            }
        }
        if open_mesh_tab && let Some(mesh_id) = self.m2_studio.selected_map {
            self.open_m2_tag_tab(TagKey::new(FourCC(*b"mesh"), mesh_id));
        }
    }
}

impl MeshViewport {
    pub(super) fn render_toolbar_legend(ui: &mut egui::Ui) {
        Self::render_terrain_type_legend(ui);
    }
}
