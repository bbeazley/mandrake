use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use egui::{CornerRadius, Margin, RichText, Stroke, Vec2};
use mandrake_conf::plugins::{
    AddonChoice, EnhancementMode, M3PluginProfile, Myth2PluginProfile, PluginProfilesConfig,
    TflPluginProfile,
};
use mandrake_tag::plugin_catalog::{
    M3PluginCatalog, M3PluginCatalogEntry, Myth2PluginInfo, Myth2PluginKind, PluginSource,
    TflEnhancementEntry, TflEnhancementSource, TflGorEntry, TflPluginCatalog, scan_m3_plugins,
    scan_myth2_plugins, scan_tfl_plugins,
};
use mandrake_tag::tfl::Game;

use crate::folders::{GlobalGameFolders, game_label, game_short_label};
use crate::mod_install::{GameInstallDirs, InstallItemStatus, InstallPreviewModal};
use crate::os_integration::{open_in_os, pick_open_files};
use crate::theme::LauncherPalette;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Myth2CategoryFilter {
    #[default]
    All,
    Maps,
    Tagsets,
    Enhancements,
    Interface,
    Addons,
    Metaserver,
    Patches,
}

impl Myth2CategoryFilter {
    const ALL: [Self; 8] = [
        Self::All,
        Self::Maps,
        Self::Tagsets,
        Self::Enhancements,
        Self::Interface,
        Self::Addons,
        Self::Metaserver,
        Self::Patches,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Maps => "Maps",
            Self::Tagsets => "Tagsets",
            Self::Enhancements => "Enhancements",
            Self::Interface => "Interface",
            Self::Addons => "Add-ons",
            Self::Metaserver => "Metaserver",
            Self::Patches => "Patches",
        }
    }

    fn matches(self, kind: Myth2PluginKind) -> bool {
        match self {
            Self::All => true,
            Self::Maps => matches!(
                kind,
                Myth2PluginKind::MapsetOrCampaign | Myth2PluginKind::TflUnityPatch
            ),
            Self::Tagsets => matches!(kind, Myth2PluginKind::Tagset),
            Self::Enhancements => kind.is_enhancement(),
            Self::Interface => matches!(kind, Myth2PluginKind::Interface),
            Self::Addons => matches!(
                kind,
                Myth2PluginKind::AddonFormations
                    | Myth2PluginKind::AddonCamera
                    | Myth2PluginKind::AddonOther
            ),
            Self::Metaserver => matches!(kind, Myth2PluginKind::Metaserver),
            Self::Patches => kind.is_required_patch(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TflCategoryFilter {
    #[default]
    All,
    Enhancements,
    GorArchives,
}

impl TflCategoryFilter {
    const ALL: [Self; 3] = [Self::All, Self::Enhancements, Self::GorArchives];

    const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Enhancements => "Enhancements",
            Self::GorArchives => ".gor Archives",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum M3CategoryFilter {
    #[default]
    All,
    Enabled,
    Disabled,
}

impl M3CategoryFilter {
    const ALL: [Self; 3] = [Self::All, Self::Enabled, Self::Disabled];

    const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Enabled => "Enabled",
            Self::Disabled => "Disabled",
        }
    }
}

#[derive(Clone, Debug)]
enum ProfileModal {
    New {
        game: Game,
        name_input: String,
    },
    Clone {
        game: Game,
        source_name: String,
        name_input: String,
    },
    Rename {
        game: Game,
        old_name: String,
        name_input: String,
    },
    ConfirmDelete {
        game: Game,
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SelectedItem {
    Myth2(PathBuf),
    TflEnhancement(PathBuf),
    TflGor(PathBuf),
    M3Plugin(PathBuf),
    M3Patch(PathBuf),
}

pub struct PluginsTabNotice {
    pub status: Option<String>,
    pub error: Option<String>,
    pub catalog_changed: bool,
}

impl PluginsTabNotice {
    fn none() -> Self {
        Self {
            status: None,
            error: None,
            catalog_changed: false,
        }
    }
}

pub struct PluginsTabState {
    pub profiles: PluginProfilesConfig,
    myth2_cache: Option<(PathBuf, Option<PathBuf>, Vec<Myth2PluginInfo>)>,
    tfl_cache: Option<(PathBuf, Option<PathBuf>, TflPluginCatalog)>,
    m3_cache: Option<(PathBuf, M3PluginCatalog)>,

    search: String,
    myth2_filter: Myth2CategoryFilter,
    tfl_filter: TflCategoryFilter,
    m3_filter: M3CategoryFilter,
    selected: Option<SelectedItem>,

    profile_modal: Option<ProfileModal>,
    install_modal: Option<InstallPreviewModal>,
    mod_picker_rx: Option<Receiver<Vec<PathBuf>>>,
}

impl PluginsTabState {
    pub fn load(config_dir: &Path) -> (Self, Option<String>) {
        let (profiles, load_err) = match PluginProfilesConfig::load_from_config_dir(config_dir) {
            Ok(cfg) => (cfg, None),
            Err(err) => (
                PluginProfilesConfig::default(),
                Some(format!(
                    "Failed to load plugins.toml (using defaults): {err}"
                )),
            ),
        };
        (
            Self {
                profiles,
                myth2_cache: None,
                tfl_cache: None,
                m3_cache: None,
                search: String::new(),
                myth2_filter: Myth2CategoryFilter::All,
                tfl_filter: TflCategoryFilter::All,
                m3_filter: M3CategoryFilter::All,
                selected: None,
                profile_modal: None,
                install_modal: None,
                mod_picker_rx: None,
            },
            load_err,
        )
    }

    pub fn invalidate_caches(&mut self) {
        self.myth2_cache = None;
        self.tfl_cache = None;
        self.m3_cache = None;
    }

    pub fn on_game_changed(&mut self) {
        self.selected = None;
        self.search.clear();
    }

    pub fn active_cli_args(&self, game: Game) -> Vec<String> {
        self.profiles.active_cli_args(game)
    }

    pub fn poll_background(&mut self, active_game: Game, folders: &GlobalGameFolders) {
        if let Some(rx) = &self.mod_picker_rx
            && let Ok(paths) = rx.try_recv()
        {
            self.mod_picker_rx = None;
            if !paths.is_empty() {
                self.open_install_preview(&paths, active_game, folders);
            }
        }
    }

    pub fn handle_dropped_files(
        &mut self,
        ctx: &egui::Context,
        active_game: Game,
        folders: &GlobalGameFolders,
    ) -> bool {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if dropped.is_empty() {
            return false;
        }
        self.open_install_preview(&dropped, active_game, folders);
        true
    }

    pub fn open_install_preview(
        &mut self,
        paths: &[PathBuf],
        active_game: Game,
        folders: &GlobalGameFolders,
    ) {
        let dirs = GameInstallDirs {
            myth2: folders.effective_dir(Game::Myth2),
            tfl: folders.effective_dir(Game::Tfl),
            myth3: folders.effective_dir(Game::Myth3),
        };
        self.install_modal = Some(InstallPreviewModal::inspect_sources(
            paths,
            active_game,
            dirs,
        ));
    }

    fn save_profiles(&self, config_dir: &Path, notice: &mut PluginsTabNotice) {
        if let Err(err) = self.profiles.save_to_config_dir(config_dir) {
            notice.error = Some(format!("Failed to save plugins.toml: {err}"));
        }
    }

    fn myth2_plugins<'a>(
        &'a mut self,
        game_dir: Option<&Path>,
        config_dir: &Path,
    ) -> &'a [Myth2PluginInfo] {
        let Some(dir) = game_dir else {
            return &[];
        };
        let dl_dir = config_dir.join("downloads");
        let downloads = dl_dir.is_dir().then_some(dl_dir);
        let cache_hit = self
            .myth2_cache
            .as_ref()
            .is_some_and(|(d, dl, _)| d == dir && *dl == downloads);
        if !cache_hit {
            let scanned = scan_myth2_plugins(dir, downloads.as_deref());
            self.myth2_cache = Some((dir.to_path_buf(), downloads, scanned));
        }
        self.myth2_cache
            .as_ref()
            .map(|(_, _, list)| list.as_slice())
            .unwrap_or(&[])
    }

    fn tfl_catalog<'a>(
        &'a mut self,
        tfl_dir: Option<&Path>,
        myth2_dir: Option<&Path>,
    ) -> Option<&'a TflPluginCatalog> {
        let dir = tfl_dir?;
        let m2_owned = myth2_dir.map(Path::to_path_buf);
        let cache_hit = self
            .tfl_cache
            .as_ref()
            .is_some_and(|(d, m2, _)| d == dir && *m2 == m2_owned);
        if !cache_hit {
            let scanned = scan_tfl_plugins(dir, myth2_dir);
            self.tfl_cache = Some((dir.to_path_buf(), m2_owned, scanned));
        }
        self.tfl_cache.as_ref().map(|(_, _, cat)| cat)
    }

    fn m3_catalog<'a>(&'a mut self, m3_dir: Option<&Path>) -> Option<&'a M3PluginCatalog> {
        let dir = m3_dir?;
        let cache_hit = self.m3_cache.as_ref().is_some_and(|(d, _)| d == dir);
        if !cache_hit {
            let scanned = scan_m3_plugins(dir);
            self.m3_cache = Some((dir.to_path_buf(), scanned));
        }
        self.m3_cache.as_ref().map(|(_, cat)| cat)
    }

    pub fn render_tab(
        &mut self,
        ui: &mut egui::Ui,
        game: Game,
        config_dir: &Path,
        folders: &GlobalGameFolders,
    ) -> PluginsTabNotice {
        let mut notice = PluginsTabNotice::none();
        let palette = LauncherPalette::for_ui(ui);

        let hovering_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files {
            egui::Frame::group(ui.style())
                .fill(palette.info_banner_bg)
                .stroke(Stroke::new(1.5, palette.info_banner_border))
                .inner_margin(Margin::same(10))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(
                            "Drop Myth II plugins, Myth III .tag files, TFL .gor archives, or .zip packs here to install.",
                        )
                        .strong()
                        .color(palette.info_banner_text),
                    );
                });
            ui.add_space(6.0);
        }

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{} — Plugins", game_label(game)))
                    .size(16.0)
                    .strong()
                    .color(palette.title_text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("Switch Game in the top bar to manage another game's plugins.")
                        .small()
                        .color(palette.muted_text),
                );
            });
        });
        ui.add_space(6.0);

        self.render_profile_bar(ui, game, config_dir, &mut notice);
        ui.add_space(8.0);

        match game {
            Game::Myth2 => self.render_myth2_view(ui, config_dir, folders, &mut notice),
            Game::Tfl => self.render_tfl_view(ui, config_dir, folders, &mut notice),
            Game::Myth3 => self.render_m3_view(ui, config_dir, folders, &mut notice),
        }

        notice
    }

    pub fn render_modals(&mut self, ctx: &egui::Context, config_dir: &Path) -> PluginsTabNotice {
        let mut notice = PluginsTabNotice::none();
        self.render_profile_modal(ctx, config_dir, &mut notice);
        self.render_install_modal(ctx, &mut notice);
        notice
    }

    fn render_profile_bar(
        &mut self,
        ui: &mut egui::Ui,
        game: Game,
        config_dir: &Path,
        notice: &mut PluginsTabNotice,
    ) {
        let palette = LauncherPalette::for_ui(ui);
        egui::Frame::group(ui.style())
            .fill(palette.card_bg)
            .stroke(Stroke::new(1.0, palette.card_border))
            .inner_margin(Margin::symmetric(12, 8))
            .corner_radius(CornerRadius::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Mod Profile:")
                            .strong()
                            .color(palette.heading_text),
                    );

                    let active_name = self.profiles.active_profile_name(game).to_owned();
                    let names: Vec<String> = self
                        .profiles
                        .profile_names(game)
                        .into_iter()
                        .map(str::to_owned)
                        .collect();

                    let mut selected_profile: Option<String> = None;
                    egui::ComboBox::from_id_salt(("plugin_profile_combo", game as u8))
                        .width(190.0)
                        .selected_text(&active_name)
                        .show_ui(ui, |ui| {
                            for name in &names {
                                if ui.selectable_label(*name == active_name, name).clicked() {
                                    selected_profile = Some(name.clone());
                                }
                            }
                        });
                    if let Some(next) = selected_profile
                        && next != active_name
                    {
                        if let Err(err) = self.profiles.set_active_profile(game, &next) {
                            notice.error = Some(err);
                        } else {
                            self.save_profiles(config_dir, notice);
                            notice.status = Some(format!(
                                "Switched {} mod profile to `{next}`",
                                game_short_label(game)
                            ));
                        }
                    }

                    if ui.button("New...").clicked() {
                        self.profile_modal = Some(ProfileModal::New {
                            game,
                            name_input: String::new(),
                        });
                    }
                    if ui.button("Clone...").clicked() {
                        self.profile_modal = Some(ProfileModal::Clone {
                            game,
                            source_name: active_name.clone(),
                            name_input: suggest_profile_clone_name(&active_name, &names),
                        });
                    }
                    if ui.button("Rename...").clicked() {
                        self.profile_modal = Some(ProfileModal::Rename {
                            game,
                            old_name: active_name.clone(),
                            name_input: active_name.clone(),
                        });
                    }

                    let can_delete = names.len() > 1;
                    let del_resp = ui
                        .add_enabled(can_delete, egui::Button::new("Delete"))
                        .on_disabled_hover_text("Cannot delete the last profile");
                    if del_resp.clicked() {
                        self.profile_modal = Some(ProfileModal::ConfirmDelete {
                            game,
                            name: active_name,
                        });
                    }

                    let arg_count = self.profiles.active_cli_args(game).len() / 2;
                    let summary = if arg_count == 0 {
                        "Default (no overrides)".to_owned()
                    } else if arg_count == 1 {
                        "1 active CLI override".to_owned()
                    } else {
                        format!("{arg_count} active CLI overrides")
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(summary).small().color(palette.muted_text));
                    });
                });
            });
    }

    fn render_action_bar(
        &mut self,
        ui: &mut egui::Ui,
        game: Game,
        game_dir: Option<&Path>,
        notice: &mut PluginsTabNotice,
    ) {
        let palette = LauncherPalette::for_ui(ui);
        ui.horizontal_wrapped(|ui| {
            let install_btn = egui::Button::new(
                RichText::new("Install Mod / ZIP...")
                    .strong()
                    .color(palette.selected_badge_text),
            )
            .fill(palette.selected_badge_bg);
            if ui
                .add_enabled(self.mod_picker_rx.is_none(), install_btn)
                .on_hover_text(
                    "Pick a .zip archive, Myth II plugin, TFL .gor, or Myth III .tag file to inspect and install",
                )
                .clicked()
            {
                let start = game_dir.map(Path::to_path_buf);
                let ctx = ui.ctx().clone();
                let (tx, rx) = mpsc::channel();
                self.mod_picker_rx = Some(rx);
                std::thread::spawn(move || {
                    let picked = pick_open_files(
                        "Select Mods or ZIP Archives to Install",
                        start.as_deref(),
                        "Myth Mods & Archives",
                        &["zip", "tag", "gor"],
                    );
                    let _ = tx.send(picked);
                    ctx.request_repaint();
                });
            }

            let folder_label = match game {
                Game::Tfl => "Open plugins/ Folder",
                _ => "Open plugins/ Folder",
            };
            if ui
                .add_enabled(game_dir.is_some(), egui::Button::new(folder_label))
                .clicked()
                && let Some(dir) = game_dir
            {
                let plugins_dir = dir.join("plugins");
                if let Err(err) = std::fs::create_dir_all(&plugins_dir) {
                    notice.error = Some(format!("Cannot open plugins folder: {err}"));
                } else if let Err(err) = open_in_os(&plugins_dir) {
                    notice.error = Some(err);
                }
            }

            if game == Game::Tfl
                && ui
                    .add_enabled(game_dir.is_some(), egui::Button::new("Open tags/ Folder"))
                    .clicked()
                && let Some(dir) = game_dir
            {
                let tags_dir = dir.join("tags");
                if let Err(err) = open_in_os(&tags_dir) {
                    notice.error = Some(err);
                }
            }

            if ui.button("Refresh").clicked() {
                self.invalidate_caches();
                notice.catalog_changed = true;
                notice.status = Some(format!(
                    "Rescanned {} plugins.",
                    game_short_label(game)
                ));
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!self.search.is_empty(), egui::Button::new("Clear"))
                    .clicked()
                {
                    self.search.clear();
                }
                ui.add_sized(
                    Vec2::new(190.0, 24.0),
                    egui::TextEdit::singleline(&mut self.search).hint_text("Search plugins..."),
                );
            });
        });
    }

    fn render_myth2_view(
        &mut self,
        ui: &mut egui::Ui,
        config_dir: &Path,
        folders: &GlobalGameFolders,
        notice: &mut PluginsTabNotice,
    ) {
        let palette = LauncherPalette::for_ui(ui);
        let m2_dir = folders.effective_dir(Game::Myth2).map(Path::to_path_buf);
        let plugins: Vec<Myth2PluginInfo> =
            self.myth2_plugins(m2_dir.as_deref(), config_dir).to_vec();

        let mut profile_dirty = false;
        self.render_myth2_quick_selectors(ui, &plugins, &mut profile_dirty);
        ui.add_space(8.0);

        self.render_action_bar(ui, Game::Myth2, m2_dir.as_deref(), notice);
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            for filter in Myth2CategoryFilter::ALL {
                let count = plugins.iter().filter(|p| filter.matches(p.kind)).count();
                let label = format!("{} ({count})", filter.label());
                if ui
                    .selectable_label(self.myth2_filter == filter, RichText::new(label).small())
                    .clicked()
                {
                    self.myth2_filter = filter;
                }
            }
        });
        ui.add_space(6.0);

        let query = self.search.trim().to_ascii_lowercase();
        let active_profile = self.profiles.active_myth2().cloned().unwrap_or_default();

        let mut filtered: Vec<Myth2PluginInfo> = plugins
            .iter()
            .filter(|p| self.myth2_filter.matches(p.kind))
            .filter(|p| {
                query.is_empty()
                    || p.plugin_name.to_ascii_lowercase().contains(&query)
                    || p.file_name.to_ascii_lowercase().contains(&query)
                    || p.kind.label().to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        if active_profile.enhancement_mode == EnhancementMode::Custom {
            let order = &active_profile.enhancement_packs;
            filtered.sort_by(|a, b| {
                let rank = |p: &Myth2PluginInfo| -> (u8, usize) {
                    if p.kind.is_enhancement() {
                        if let Some(pos) = find_ci_index(order, &p.plugin_name)
                            .or_else(|| find_ci_index(order, &p.file_name))
                        {
                            (0, pos)
                        } else {
                            (1, usize::MAX)
                        }
                    } else {
                        (2, usize::MAX)
                    }
                };
                rank(a).cmp(&rank(b)).then_with(|| {
                    a.plugin_name
                        .to_ascii_lowercase()
                        .cmp(&b.plugin_name.to_ascii_lowercase())
                })
            });
        }

        if let Some(SelectedItem::Myth2(path)) = &self.selected {
            if !plugins.iter().any(|p| &p.path == path) {
                self.selected = filtered
                    .first()
                    .map(|p| SelectedItem::Myth2(p.path.clone()));
            }
        } else {
            self.selected = filtered
                .first()
                .map(|p| SelectedItem::Myth2(p.path.clone()));
        }

        let mut toggle_disabled: Option<(String, bool)> = None;
        let mut toggle_enhancement: Option<(String, bool)> = None;
        let mut move_enhancement: Option<(String, i32)> = None;
        let mut quick_assign: Option<Myth2QuickAssign> = None;

        let selected_snapshot = self.selected.clone();
        let mut next_selected = self.selected.clone();

        split_list_and_inspector(
            ui,
            &palette,
            |ui, inner_h| {
                if m2_dir.is_none() {
                    ui.label(
                        RichText::new(
                            "Configure your Myth II data folder in Games & Folders to browse installed plugins.",
                        )
                        .color(palette.muted_text),
                    );
                } else if filtered.is_empty() {
                    ui.label(
                        RichText::new("No plugins match the current filter.")
                            .italics()
                            .color(palette.muted_text),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("myth2_plugin_list")
                        .max_height(inner_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for info in &filtered {
                                let is_selected = matches!(
                                    &next_selected,
                                    Some(SelectedItem::Myth2(p)) if p == &info.path
                                );
                                let row_bg = if is_selected {
                                    palette.card_selected_bg
                                } else {
                                    palette.canvas_bg
                                };
                                let row_border = if is_selected {
                                    palette.card_selected_border
                                } else {
                                    palette.card_border
                                };

                                let resp = egui::Frame::new()
                                    .fill(row_bg)
                                    .stroke(Stroke::new(1.0, row_border))
                                    .inner_margin(Margin::symmetric(8, 5))
                                    .corner_radius(CornerRadius::same(5))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            match info.kind {
                                                Myth2PluginKind::RequiredPatch => {
                                                    pill_badge(
                                                        ui,
                                                        "Locked",
                                                        palette.info_banner_bg,
                                                        palette.info_banner_border,
                                                        palette.info_banner_text,
                                                    )
                                                    .on_hover_text(
                                                        "Required Myth II patch (always loaded)",
                                                    );
                                                }
                                                Myth2PluginKind::MapsetOrCampaign
                                                | Myth2PluginKind::Tagset
                                                | Myth2PluginKind::TflUnityPatch => {
                                                    let mut enabled = !contains_ci(
                                                        &active_profile.disabled_plugins,
                                                        &info.plugin_name,
                                                    );
                                                    if ui.checkbox(&mut enabled, "").changed() {
                                                        toggle_disabled = Some((
                                                            info.plugin_name.clone(),
                                                            enabled,
                                                        ));
                                                    }
                                                }
                                                Myth2PluginKind::EnhancementDetail
                                                | Myth2PluginKind::EnhancementHdSprites => {
                                                    match active_profile.enhancement_mode {
                                                        EnhancementMode::Custom => {
                                                            let pos = find_ci_index(
                                                                &active_profile.enhancement_packs,
                                                                &info.plugin_name,
                                                            );
                                                            let mut enabled = pos.is_some();
                                                            if ui
                                                                .checkbox(&mut enabled, "")
                                                                .changed()
                                                            {
                                                                toggle_enhancement = Some((
                                                                    info.plugin_name.clone(),
                                                                    enabled,
                                                                ));
                                                            }
                                                            if let Some(idx) = pos {
                                                                let total = active_profile
                                                                    .enhancement_packs
                                                                    .len();
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "#{}",
                                                                        idx + 1
                                                                    ))
                                                                    .small()
                                                                    .strong()
                                                                    .color(palette.accent_text),
                                                                );
                                                                if ui
                                                                    .add_enabled(
                                                                        idx > 0,
                                                                        egui::Button::new("^")
                                                                            .small(),
                                                                    )
                                                                    .on_hover_text(
                                                                        "Move earlier in load order",
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    move_enhancement = Some((
                                                                        info.plugin_name.clone(),
                                                                        -1,
                                                                    ));
                                                                }
                                                                if ui
                                                                    .add_enabled(
                                                                        idx + 1 < total,
                                                                        egui::Button::new("v")
                                                                            .small(),
                                                                    )
                                                                    .on_hover_text(
                                                                        "Move later in load order",
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    move_enhancement = Some((
                                                                        info.plugin_name.clone(),
                                                                        1,
                                                                    ));
                                                                }
                                                            }
                                                        }
                                                        EnhancementMode::Auto => {
                                                            pill_badge(
                                                                ui,
                                                                "Auto",
                                                                palette.info_banner_bg,
                                                                palette.info_banner_border,
                                                                palette.info_banner_text,
                                                            );
                                                        }
                                                        EnhancementMode::None => {
                                                            pill_badge(
                                                                ui,
                                                                "Off",
                                                                palette.card_bg,
                                                                palette.card_border,
                                                                palette.muted_text,
                                                            );
                                                        }
                                                    }
                                                }
                                                Myth2PluginKind::Interface => {
                                                    let active = active_profile
                                                        .interface
                                                        .as_deref()
                                                        .is_some_and(|s| {
                                                            s.eq_ignore_ascii_case(
                                                                &info.plugin_name,
                                                            ) || s.eq_ignore_ascii_case(
                                                                &info.file_name,
                                                            )
                                                        });
                                                    if active {
                                                        pill_badge(
                                                            ui,
                                                            "Active",
                                                            palette.selected_badge_bg,
                                                            palette.selected_badge_border,
                                                            palette.selected_badge_text,
                                                        );
                                                    } else {
                                                        pill_badge(
                                                            ui,
                                                            "UI",
                                                            palette.card_bg,
                                                            palette.card_border,
                                                            palette.secondary_text,
                                                        );
                                                    }
                                                }
                                                Myth2PluginKind::AddonFormations => {
                                                    let active = matches!(
                                                        &active_profile.formation_addon,
                                                        AddonChoice::Named(n)
                                                            if n.eq_ignore_ascii_case(&info.plugin_name)
                                                                || n.eq_ignore_ascii_case(&info.file_name)
                                                    );
                                                    render_addon_row_pill(
                                                        ui,
                                                        active,
                                                        &active_profile.formation_addon,
                                                        &palette,
                                                    );
                                                }
                                                Myth2PluginKind::AddonCamera => {
                                                    let active = matches!(
                                                        &active_profile.camera_addon,
                                                        AddonChoice::Named(n)
                                                            if n.eq_ignore_ascii_case(&info.plugin_name)
                                                                || n.eq_ignore_ascii_case(&info.file_name)
                                                    );
                                                    render_addon_row_pill(
                                                        ui,
                                                        active,
                                                        &active_profile.camera_addon,
                                                        &palette,
                                                    );
                                                }
                                                Myth2PluginKind::AddonOther => {
                                                    pill_badge(
                                                        ui,
                                                        "Add-on",
                                                        palette.card_bg,
                                                        palette.card_border,
                                                        palette.secondary_text,
                                                    );
                                                }
                                                Myth2PluginKind::Metaserver => {
                                                    let active = active_profile
                                                        .metaserver
                                                        .as_deref()
                                                        .is_some_and(|s| {
                                                            s.eq_ignore_ascii_case(
                                                                &info.plugin_name,
                                                            ) || s.eq_ignore_ascii_case(
                                                                &info.file_name,
                                                            )
                                                        });
                                                    if active {
                                                        pill_badge(
                                                            ui,
                                                            "Active",
                                                            palette.selected_badge_bg,
                                                            palette.selected_badge_border,
                                                            palette.selected_badge_text,
                                                        );
                                                    } else {
                                                        pill_badge(
                                                            ui,
                                                            "Meta",
                                                            palette.card_bg,
                                                            palette.card_border,
                                                            palette.secondary_text,
                                                        );
                                                    }
                                                }
                                            }

                                            let title_resp = ui.add(
                                                egui::Label::new(
                                                    RichText::new(&info.plugin_name)
                                                        .strong()
                                                        .color(palette.body_text),
                                                )
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                            );
                                            if title_resp.clicked() {
                                                next_selected =
                                                    Some(SelectedItem::Myth2(info.path.clone()));
                                            }

                                            if !info.missing_dependencies.is_empty() {
                                                pill_badge(
                                                    ui,
                                                    "Missing Dep",
                                                    palette.error_banner_bg,
                                                    palette.error_banner_border,
                                                    palette.error_banner_text,
                                                );
                                            }
                                            if info.source == PluginSource::Downloaded {
                                                pill_badge(
                                                    ui,
                                                    "DL",
                                                    palette.warn_banner_bg,
                                                    palette.warn_banner_border,
                                                    palette.warn_banner_text,
                                                )
                                                .on_hover_text("Downloaded plugin");
                                            }

                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format_bytes(info.file_size))
                                                            .small()
                                                            .color(palette.muted_text),
                                                    );
                                                    ui.label(
                                                        RichText::new(info.kind.label())
                                                            .small()
                                                            .color(palette.secondary_text),
                                                    );
                                                },
                                            );
                                        });
                                    })
                                    .response;

                                if resp.interact(egui::Sense::click()).clicked() {
                                    next_selected = Some(SelectedItem::Myth2(info.path.clone()));
                                }
                                ui.add_space(4.0);
                            }
                        });
                }
            },
            |ui, inner_h| {
                let selected_info = match &selected_snapshot {
                    Some(SelectedItem::Myth2(path)) => plugins.iter().find(|p| &p.path == path),
                    _ => None,
                };
                render_myth2_inspector(ui, inner_h, selected_info, &mut quick_assign, notice);
            },
        );
        self.selected = next_selected;

        if let Some((name, enabled)) = toggle_disabled {
            let prof = self.profiles.active_myth2_mut();
            set_disabled_flag(&mut prof.disabled_plugins, &name, !enabled);
            profile_dirty = true;
        }
        if let Some((name, enabled)) = toggle_enhancement {
            let prof = self.profiles.active_myth2_mut();
            set_ordered_list_member(&mut prof.enhancement_packs, &name, enabled);
            profile_dirty = true;
        }
        if let Some((name, delta)) = move_enhancement {
            let prof = self.profiles.active_myth2_mut();
            if move_ordered_list_item(&mut prof.enhancement_packs, &name, delta) {
                profile_dirty = true;
            }
        }
        if let Some(action) = quick_assign {
            let prof = self.profiles.active_myth2_mut();
            match action {
                Myth2QuickAssign::Interface(name) => prof.interface = Some(name),
                Myth2QuickAssign::Formations(name) => {
                    prof.formation_addon = AddonChoice::Named(name)
                }
                Myth2QuickAssign::Camera(name) => prof.camera_addon = AddonChoice::Named(name),
                Myth2QuickAssign::Metaserver(name) => prof.metaserver = Some(name),
            }
            profile_dirty = true;
        }

        if profile_dirty {
            self.save_profiles(config_dir, notice);
        }
    }

    fn render_myth2_quick_selectors(
        &mut self,
        ui: &mut egui::Ui,
        plugins: &[Myth2PluginInfo],
        dirty: &mut bool,
    ) {
        let palette = LauncherPalette::for_ui(ui);
        let interface_plugins: Vec<String> = plugins
            .iter()
            .filter(|p| p.kind == Myth2PluginKind::Interface)
            .map(|p| p.plugin_name.clone())
            .collect();
        let formation_plugins: Vec<String> = plugins
            .iter()
            .filter(|p| p.kind == Myth2PluginKind::AddonFormations)
            .map(|p| p.plugin_name.clone())
            .collect();
        let camera_plugins: Vec<String> = plugins
            .iter()
            .filter(|p| p.kind == Myth2PluginKind::AddonCamera)
            .map(|p| p.plugin_name.clone())
            .collect();
        let metaserver_plugins: Vec<String> = plugins
            .iter()
            .filter(|p| p.kind == Myth2PluginKind::Metaserver)
            .map(|p| p.plugin_name.clone())
            .collect();

        let profile: &mut Myth2PluginProfile = self.profiles.active_myth2_mut();

        egui::Frame::group(ui.style())
            .fill(palette.card_bg)
            .stroke(Stroke::new(1.0, palette.card_border))
            .inner_margin(Margin::symmetric(12, 8))
            .corner_radius(CornerRadius::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Enhancements:")
                            .small()
                            .strong()
                            .color(palette.secondary_text),
                    );
                    for mode in [
                        EnhancementMode::Auto,
                        EnhancementMode::None,
                        EnhancementMode::Custom,
                    ] {
                        if ui
                            .selectable_label(
                                profile.enhancement_mode == mode,
                                RichText::new(mode.label()).small(),
                            )
                            .clicked()
                            && profile.enhancement_mode != mode
                        {
                            profile.enhancement_mode = mode;
                            *dirty = true;
                        }
                    }

                    ui.separator();
                    ui.label(
                        RichText::new("Interface:")
                            .small()
                            .strong()
                            .color(palette.secondary_text),
                    );
                    let iface_label = match profile.interface.as_deref() {
                        None => "Inherit Preset".to_owned(),
                        Some(v) if v.eq_ignore_ascii_case("800x600") => "800x600".to_owned(),
                        Some(v) if v.eq_ignore_ascii_case("stock") => "Stock".to_owned(),
                        Some(other) => other.to_owned(),
                    };
                    egui::ComboBox::from_id_salt("m2_iface_override")
                        .width(155.0)
                        .selected_text(iface_label)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(profile.interface.is_none(), "Inherit Preset")
                                .clicked()
                                && profile.interface.is_some()
                            {
                                profile.interface = None;
                                *dirty = true;
                            }
                            if ui
                                .selectable_label(
                                    profile
                                        .interface
                                        .as_deref()
                                        .is_some_and(|v| v.eq_ignore_ascii_case("800x600")),
                                    "800x600",
                                )
                                .clicked()
                            {
                                profile.interface = Some("800x600".to_owned());
                                *dirty = true;
                            }
                            if ui
                                .selectable_label(
                                    profile
                                        .interface
                                        .as_deref()
                                        .is_some_and(|v| v.eq_ignore_ascii_case("stock")),
                                    "Stock",
                                )
                                .clicked()
                            {
                                profile.interface = Some("stock".to_owned());
                                *dirty = true;
                            }
                            for name in &interface_plugins {
                                let selected = profile
                                    .interface
                                    .as_deref()
                                    .is_some_and(|v| v.eq_ignore_ascii_case(name));
                                if ui.selectable_label(selected, name).clicked() {
                                    profile.interface = Some(name.clone());
                                    *dirty = true;
                                }
                            }
                        });

                    ui.separator();
                    ui.label(
                        RichText::new("Metaserver:")
                            .small()
                            .strong()
                            .color(palette.secondary_text),
                    );
                    let meta_label = profile
                        .metaserver
                        .as_deref()
                        .unwrap_or("Default")
                        .to_owned();
                    egui::ComboBox::from_id_salt("m2_meta_override")
                        .width(150.0)
                        .selected_text(meta_label)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(profile.metaserver.is_none(), "Default")
                                .clicked()
                                && profile.metaserver.is_some()
                            {
                                profile.metaserver = None;
                                *dirty = true;
                            }
                            for name in &metaserver_plugins {
                                let selected = profile
                                    .metaserver
                                    .as_deref()
                                    .is_some_and(|v| v.eq_ignore_ascii_case(name));
                                if ui.selectable_label(selected, name).clicked() {
                                    profile.metaserver = Some(name.clone());
                                    *dirty = true;
                                }
                            }
                        });
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Formations Add-on:")
                            .small()
                            .strong()
                            .color(palette.secondary_text),
                    );
                    if addon_choice_combo(
                        ui,
                        "m2_formation_addon",
                        190.0,
                        &mut profile.formation_addon,
                        &formation_plugins,
                    ) {
                        *dirty = true;
                    }

                    ui.separator();
                    ui.label(
                        RichText::new("Camera Add-on:")
                            .small()
                            .strong()
                            .color(palette.secondary_text),
                    );
                    if addon_choice_combo(
                        ui,
                        "m2_camera_addon",
                        190.0,
                        &mut profile.camera_addon,
                        &camera_plugins,
                    ) {
                        *dirty = true;
                    }
                });
            });
    }

    fn render_tfl_view(
        &mut self,
        ui: &mut egui::Ui,
        config_dir: &Path,
        folders: &GlobalGameFolders,
        notice: &mut PluginsTabNotice,
    ) {
        let palette = LauncherPalette::for_ui(ui);
        let tfl_dir = folders.effective_dir(Game::Tfl).map(Path::to_path_buf);
        let m2_dir = folders.effective_dir(Game::Myth2).map(Path::to_path_buf);
        let catalog = self
            .tfl_catalog(tfl_dir.as_deref(), m2_dir.as_deref())
            .cloned()
            .unwrap_or_default();

        let mut profile_dirty = false;
        {
            let profile: &mut TflPluginProfile = self.profiles.active_tfl_mut();
            egui::Frame::group(ui.style())
                .fill(palette.card_bg)
                .stroke(Stroke::new(1.0, palette.card_border))
                .inner_margin(Margin::symmetric(12, 8))
                .corner_radius(CornerRadius::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Enhancements:")
                                .small()
                                .strong()
                                .color(palette.secondary_text),
                        );
                        for mode in [
                            EnhancementMode::Auto,
                            EnhancementMode::None,
                            EnhancementMode::Custom,
                        ] {
                            if ui
                                .selectable_label(
                                    profile.enhancement_mode == mode,
                                    RichText::new(mode.label()).small(),
                                )
                                .clicked()
                                && profile.enhancement_mode != mode
                            {
                                profile.enhancement_mode = mode;
                                profile_dirty = true;
                            }
                        }

                        ui.separator();
                        let loose = catalog.local_loose_file_count;
                        let loose_text = if loose == 0 {
                            "tags/Local/: no loose overrides".to_owned()
                        } else {
                            format!("tags/Local/: {loose} loose tag file(s)")
                        };
                        ui.label(RichText::new(loose_text).small().color(palette.muted_text));
                    });
                });
        }
        ui.add_space(8.0);

        self.render_action_bar(ui, Game::Tfl, tfl_dir.as_deref(), notice);
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            for filter in TflCategoryFilter::ALL {
                let count = match filter {
                    TflCategoryFilter::All => {
                        catalog.enhancement_packs.len() + catalog.gor_files.len()
                    }
                    TflCategoryFilter::Enhancements => catalog.enhancement_packs.len(),
                    TflCategoryFilter::GorArchives => catalog.gor_files.len(),
                };
                if ui
                    .selectable_label(
                        self.tfl_filter == filter,
                        RichText::new(format!("{} ({count})", filter.label())).small(),
                    )
                    .clicked()
                {
                    self.tfl_filter = filter;
                }
            }
        });
        ui.add_space(6.0);

        let query = self.search.trim().to_ascii_lowercase();
        let active_profile = self.profiles.active_tfl().cloned().unwrap_or_default();

        let mut enhancements: Vec<TflEnhancementEntry> = if matches!(
            self.tfl_filter,
            TflCategoryFilter::All | TflCategoryFilter::Enhancements
        ) {
            catalog
                .enhancement_packs
                .iter()
                .filter(|e| {
                    query.is_empty()
                        || e.plugin_name.to_ascii_lowercase().contains(&query)
                        || e.file_name.to_ascii_lowercase().contains(&query)
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        if active_profile.enhancement_mode == EnhancementMode::Custom {
            let order = &active_profile.enhancement_packs;
            enhancements.sort_by(|a, b| {
                let ra = find_ci_index(order, &a.plugin_name).unwrap_or(usize::MAX);
                let rb = find_ci_index(order, &b.plugin_name).unwrap_or(usize::MAX);
                ra.cmp(&rb).then_with(|| {
                    a.plugin_name
                        .to_ascii_lowercase()
                        .cmp(&b.plugin_name.to_ascii_lowercase())
                })
            });
        }

        let gors: Vec<TflGorEntry> = if matches!(
            self.tfl_filter,
            TflCategoryFilter::All | TflCategoryFilter::GorArchives
        ) {
            catalog
                .gor_files
                .iter()
                .filter(|g| {
                    query.is_empty()
                        || g.file_name.to_ascii_lowercase().contains(&query)
                        || g.archive_name.to_ascii_lowercase().contains(&query)
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

        if !matches!(
            self.selected,
            Some(SelectedItem::TflEnhancement(_) | SelectedItem::TflGor(_))
        ) {
            self.selected = enhancements
                .first()
                .map(|e| SelectedItem::TflEnhancement(e.path.clone()))
                .or_else(|| gors.first().map(|g| SelectedItem::TflGor(g.path.clone())));
        }

        let mut toggle_enhancement: Option<(String, bool)> = None;
        let mut move_enhancement: Option<(String, i32)> = None;
        let selected_snapshot = self.selected.clone();
        let mut next_selected = self.selected.clone();

        split_list_and_inspector(
            ui,
            &palette,
            |ui, inner_h| {
                if tfl_dir.is_none() {
                    ui.label(
                        RichText::new(
                            "Configure your TFL data folder in Games & Folders to browse archives and packs.",
                        )
                        .color(palette.muted_text),
                    );
                } else if enhancements.is_empty() && gors.is_empty() {
                    ui.label(
                        RichText::new("No TFL archives or enhancement packs found.")
                            .italics()
                            .color(palette.muted_text),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("tfl_plugin_list")
                        .max_height(inner_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for pack in &enhancements {
                                let is_selected = matches!(
                                    &next_selected,
                                    Some(SelectedItem::TflEnhancement(p)) if p == &pack.path
                                );
                                let row_bg = if is_selected {
                                    palette.card_selected_bg
                                } else {
                                    palette.canvas_bg
                                };
                                let row_border = if is_selected {
                                    palette.card_selected_border
                                } else {
                                    palette.card_border
                                };
                                let resp = egui::Frame::new()
                                    .fill(row_bg)
                                    .stroke(Stroke::new(1.0, row_border))
                                    .inner_margin(Margin::symmetric(8, 5))
                                    .corner_radius(CornerRadius::same(5))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            match active_profile.enhancement_mode {
                                                EnhancementMode::Custom => {
                                                    let pos = find_ci_index(
                                                        &active_profile.enhancement_packs,
                                                        &pack.plugin_name,
                                                    );
                                                    let mut enabled = pos.is_some();
                                                    if ui.checkbox(&mut enabled, "").changed() {
                                                        toggle_enhancement = Some((
                                                            pack.plugin_name.clone(),
                                                            enabled,
                                                        ));
                                                    }
                                                    if let Some(idx) = pos {
                                                        let total =
                                                            active_profile.enhancement_packs.len();
                                                        ui.label(
                                                            RichText::new(format!("#{}", idx + 1))
                                                                .small()
                                                                .strong()
                                                                .color(palette.accent_text),
                                                        );
                                                        if ui
                                                            .add_enabled(
                                                                idx > 0,
                                                                egui::Button::new("^").small(),
                                                            )
                                                            .clicked()
                                                        {
                                                            move_enhancement = Some((
                                                                pack.plugin_name.clone(),
                                                                -1,
                                                            ));
                                                        }
                                                        if ui
                                                            .add_enabled(
                                                                idx + 1 < total,
                                                                egui::Button::new("v").small(),
                                                            )
                                                            .clicked()
                                                        {
                                                            move_enhancement =
                                                                Some((pack.plugin_name.clone(), 1));
                                                        }
                                                    }
                                                }
                                                EnhancementMode::Auto => {
                                                    pill_badge(
                                                        ui,
                                                        "Auto",
                                                        palette.info_banner_bg,
                                                        palette.info_banner_border,
                                                        palette.info_banner_text,
                                                    );
                                                }
                                                EnhancementMode::None => {
                                                    pill_badge(
                                                        ui,
                                                        "Off",
                                                        palette.card_bg,
                                                        palette.card_border,
                                                        palette.muted_text,
                                                    );
                                                }
                                            }
                                            let title_resp = ui.add(
                                                egui::Label::new(
                                                    RichText::new(&pack.plugin_name)
                                                        .strong()
                                                        .color(palette.body_text),
                                                )
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                            );
                                            if title_resp.clicked() {
                                                next_selected = Some(SelectedItem::TflEnhancement(
                                                    pack.path.clone(),
                                                ));
                                            }
                                            let src_label = match pack.source {
                                                TflEnhancementSource::TflDir => "TFL",
                                                TflEnhancementSource::Myth2Fallback => "Myth II",
                                            };
                                            pill_badge(
                                                ui,
                                                src_label,
                                                palette.card_bg,
                                                palette.card_border,
                                                palette.secondary_text,
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format_bytes(pack.file_size))
                                                            .small()
                                                            .color(palette.muted_text),
                                                    );
                                                    ui.label(
                                                        RichText::new(pack.kind.label())
                                                            .small()
                                                            .color(palette.secondary_text),
                                                    );
                                                },
                                            );
                                        });
                                    })
                                    .response;
                                if resp.interact(egui::Sense::click()).clicked() {
                                    next_selected =
                                        Some(SelectedItem::TflEnhancement(pack.path.clone()));
                                }
                                ui.add_space(4.0);
                            }

                            for gor in &gors {
                                let is_selected = matches!(
                                    &next_selected,
                                    Some(SelectedItem::TflGor(p)) if p == &gor.path
                                );
                                let row_bg = if is_selected {
                                    palette.card_selected_bg
                                } else {
                                    palette.canvas_bg
                                };
                                let row_border = if is_selected {
                                    palette.card_selected_border
                                } else {
                                    palette.card_border
                                };
                                let resp = egui::Frame::new()
                                    .fill(row_bg)
                                    .stroke(Stroke::new(1.0, row_border))
                                    .inner_margin(Margin::symmetric(8, 5))
                                    .corner_radius(CornerRadius::same(5))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            if gor.is_stock {
                                                pill_badge(
                                                    ui,
                                                    "Stock",
                                                    palette.info_banner_bg,
                                                    palette.info_banner_border,
                                                    palette.info_banner_text,
                                                );
                                            } else {
                                                pill_badge(
                                                    ui,
                                                    "Custom",
                                                    palette.selected_badge_bg,
                                                    palette.selected_badge_border,
                                                    palette.selected_badge_text,
                                                );
                                            }
                                            let title_resp = ui.add(
                                                egui::Label::new(
                                                    RichText::new(&gor.file_name)
                                                        .strong()
                                                        .color(palette.body_text),
                                                )
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                            );
                                            if title_resp.clicked() {
                                                next_selected =
                                                    Some(SelectedItem::TflGor(gor.path.clone()));
                                            }
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format_bytes(gor.file_size))
                                                            .small()
                                                            .color(palette.muted_text),
                                                    );
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} tags",
                                                            gor.tag_count
                                                        ))
                                                        .small()
                                                        .color(palette.secondary_text),
                                                    );
                                                },
                                            );
                                        });
                                    })
                                    .response;
                                if resp.interact(egui::Sense::click()).clicked() {
                                    next_selected = Some(SelectedItem::TflGor(gor.path.clone()));
                                }
                                ui.add_space(4.0);
                            }
                        });
                }
            },
            |ui, inner_h| {
                render_tfl_inspector(ui, inner_h, &selected_snapshot, &catalog, notice);
            },
        );
        self.selected = next_selected;

        if let Some((name, enabled)) = toggle_enhancement {
            let prof = self.profiles.active_tfl_mut();
            set_ordered_list_member(&mut prof.enhancement_packs, &name, enabled);
            profile_dirty = true;
        }
        if let Some((name, delta)) = move_enhancement {
            let prof = self.profiles.active_tfl_mut();
            if move_ordered_list_item(&mut prof.enhancement_packs, &name, delta) {
                profile_dirty = true;
            }
        }
        if profile_dirty {
            self.save_profiles(config_dir, notice);
        }
    }

    fn render_m3_view(
        &mut self,
        ui: &mut egui::Ui,
        config_dir: &Path,
        folders: &GlobalGameFolders,
        notice: &mut PluginsTabNotice,
    ) {
        let palette = LauncherPalette::for_ui(ui);
        let m3_dir = folders.effective_dir(Game::Myth3).map(Path::to_path_buf);
        let catalog = self
            .m3_catalog(m3_dir.as_deref())
            .cloned()
            .unwrap_or_default();

        let mut profile_dirty = false;
        {
            let profile: &mut M3PluginProfile = self.profiles.active_myth3_mut();
            egui::Frame::group(ui.style())
                .fill(palette.card_bg)
                .stroke(Stroke::new(1.0, palette.card_border))
                .inner_margin(Margin::symmetric(12, 8))
                .corner_radius(CornerRadius::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let local_label = format!(
                            "Load loose overrides from local/ (--m3-local, {} files)",
                            catalog.local_loose_tag_count
                        );
                        if ui
                            .checkbox(&mut profile.local_overrides, local_label)
                            .changed()
                        {
                            profile_dirty = true;
                        }
                        ui.separator();
                        if catalog.has_ff_patch {
                            pill_badge(
                                ui,
                                "ffPatch.tag OK",
                                palette.info_banner_bg,
                                palette.info_banner_border,
                                palette.info_banner_text,
                            );
                        } else {
                            pill_badge(
                                ui,
                                "ffPatch.tag missing",
                                palette.warn_banner_bg,
                                palette.warn_banner_border,
                                palette.warn_banner_text,
                            );
                        }
                        if catalog.has_ballistic_plugin {
                            pill_badge(
                                ui,
                                "ballistic.tag present",
                                palette.card_bg,
                                palette.card_border,
                                palette.secondary_text,
                            );
                        }
                    });
                });
        }
        ui.add_space(8.0);

        self.render_action_bar(ui, Game::Myth3, m3_dir.as_deref(), notice);
        ui.add_space(6.0);

        let active_profile = self.profiles.active_myth3().cloned().unwrap_or_default();
        let enabled_count = catalog
            .plugins
            .iter()
            .filter(|p| m3_plugin_order_index(&active_profile.plugins, p).is_some())
            .count();
        let disabled_count = catalog.plugins.len().saturating_sub(enabled_count);

        ui.horizontal_wrapped(|ui| {
            for filter in M3CategoryFilter::ALL {
                let count = match filter {
                    M3CategoryFilter::All => catalog.plugins.len(),
                    M3CategoryFilter::Enabled => enabled_count,
                    M3CategoryFilter::Disabled => disabled_count,
                };
                if ui
                    .selectable_label(
                        self.m3_filter == filter,
                        RichText::new(format!("{} ({count})", filter.label())).small(),
                    )
                    .clicked()
                {
                    self.m3_filter = filter;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("Enabled .tag plugins load top-to-bottom via --plugin")
                        .small()
                        .color(palette.muted_text),
                );
            });
        });
        ui.add_space(6.0);

        let query = self.search.trim().to_ascii_lowercase();
        let mut entries: Vec<M3PluginCatalogEntry> = catalog
            .plugins
            .iter()
            .filter(|p| {
                let is_en = m3_plugin_order_index(&active_profile.plugins, p).is_some();
                match self.m3_filter {
                    M3CategoryFilter::All => true,
                    M3CategoryFilter::Enabled => is_en,
                    M3CategoryFilter::Disabled => !is_en,
                }
            })
            .filter(|p| {
                query.is_empty()
                    || p.file_name.to_ascii_lowercase().contains(&query)
                    || p.header_name.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        entries.sort_by(|a, b| {
            let ra = m3_plugin_order_index(&active_profile.plugins, a).unwrap_or(usize::MAX);
            let rb = m3_plugin_order_index(&active_profile.plugins, b).unwrap_or(usize::MAX);
            ra.cmp(&rb).then_with(|| {
                a.file_name
                    .to_ascii_lowercase()
                    .cmp(&b.file_name.to_ascii_lowercase())
            })
        });

        if !matches!(
            self.selected,
            Some(SelectedItem::M3Plugin(_) | SelectedItem::M3Patch(_))
        ) {
            self.selected = entries
                .first()
                .map(|p| SelectedItem::M3Plugin(p.path.clone()))
                .or_else(|| catalog.ff_patch_path.clone().map(SelectedItem::M3Patch));
        }

        let mut toggle_m3: Option<(String, bool)> = None;
        let mut move_m3: Option<(String, i32)> = None;
        let selected_snapshot = self.selected.clone();
        let mut next_selected = self.selected.clone();

        split_list_and_inspector(
            ui,
            &palette,
            |ui, inner_h| {
                if m3_dir.is_none() {
                    ui.label(
                        RichText::new(
                            "Configure your Myth III data folder in Games & Folders to browse plugins.",
                        )
                        .color(palette.muted_text),
                    );
                } else if entries.is_empty() && catalog.ff_patch_path.is_none() {
                    ui.label(
                        RichText::new("No Myth III .tag plugins found in plugins/.")
                            .italics()
                            .color(palette.muted_text),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("m3_plugin_list")
                        .max_height(inner_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if let Some(ff_path) = &catalog.ff_patch_path
                                && self.m3_filter == M3CategoryFilter::All
                            {
                                let is_selected = matches!(
                                    &next_selected,
                                    Some(SelectedItem::M3Patch(p)) if p == ff_path
                                );
                                let resp = egui::Frame::new()
                                    .fill(if is_selected {
                                        palette.card_selected_bg
                                    } else {
                                        palette.canvas_bg
                                    })
                                    .stroke(Stroke::new(
                                        1.0,
                                        if is_selected {
                                            palette.card_selected_border
                                        } else {
                                            palette.card_border
                                        },
                                    ))
                                    .inner_margin(Margin::symmetric(8, 5))
                                    .corner_radius(CornerRadius::same(5))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            pill_badge(
                                                ui,
                                                "Locked",
                                                palette.info_banner_bg,
                                                palette.info_banner_border,
                                                palette.info_banner_text,
                                            )
                                            .on_hover_text("Protected Myth III base patch");
                                            ui.label(
                                                RichText::new("ffPatch.tag")
                                                    .strong()
                                                    .color(palette.body_text),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new("Base Patch")
                                                            .small()
                                                            .color(palette.secondary_text),
                                                    );
                                                },
                                            );
                                        });
                                    })
                                    .response;
                                if resp.interact(egui::Sense::click()).clicked() {
                                    next_selected = Some(SelectedItem::M3Patch(ff_path.clone()));
                                }
                                ui.add_space(4.0);
                            }

                            for entry in &entries {
                                let pos = m3_plugin_order_index(&active_profile.plugins, entry);
                                let is_selected = matches!(
                                    &next_selected,
                                    Some(SelectedItem::M3Plugin(p)) if p == &entry.path
                                );
                                let resp = egui::Frame::new()
                                    .fill(if is_selected {
                                        palette.card_selected_bg
                                    } else {
                                        palette.canvas_bg
                                    })
                                    .stroke(Stroke::new(
                                        1.0,
                                        if is_selected {
                                            palette.card_selected_border
                                        } else {
                                            palette.card_border
                                        },
                                    ))
                                    .inner_margin(Margin::symmetric(8, 5))
                                    .corner_radius(CornerRadius::same(5))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            let mut enabled = pos.is_some();
                                            if ui.checkbox(&mut enabled, "").changed() {
                                                toggle_m3 =
                                                    Some((entry.file_name.clone(), enabled));
                                            }
                                            if let Some(idx) = pos {
                                                let total = active_profile.plugins.len();
                                                ui.label(
                                                    RichText::new(format!("#{}", idx + 1))
                                                        .small()
                                                        .strong()
                                                        .color(palette.accent_text),
                                                );
                                                if ui
                                                    .add_enabled(
                                                        idx > 0,
                                                        egui::Button::new("^").small(),
                                                    )
                                                    .on_hover_text("Move earlier in load order")
                                                    .clicked()
                                                {
                                                    move_m3 = Some((entry.file_name.clone(), -1));
                                                }
                                                if ui
                                                    .add_enabled(
                                                        idx + 1 < total,
                                                        egui::Button::new("v").small(),
                                                    )
                                                    .on_hover_text("Move later in load order")
                                                    .clicked()
                                                {
                                                    move_m3 = Some((entry.file_name.clone(), 1));
                                                }
                                            }
                                            let display = if entry.header_name.is_empty() {
                                                entry.file_name.as_str()
                                            } else {
                                                entry.header_name.as_str()
                                            };
                                            let title_resp = ui.add(
                                                egui::Label::new(
                                                    RichText::new(display)
                                                        .strong()
                                                        .color(palette.body_text),
                                                )
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                            );
                                            if title_resp.clicked() {
                                                next_selected = Some(SelectedItem::M3Plugin(
                                                    entry.path.clone(),
                                                ));
                                            }
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format_bytes(
                                                            entry.file_size,
                                                        ))
                                                        .small()
                                                        .color(palette.muted_text),
                                                    );
                                                    if entry.map_count > 0 {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "{} maps",
                                                                entry.map_count
                                                            ))
                                                            .small()
                                                            .color(palette.secondary_text),
                                                        );
                                                    }
                                                },
                                            );
                                        });
                                    })
                                    .response;
                                if resp.interact(egui::Sense::click()).clicked() {
                                    next_selected =
                                        Some(SelectedItem::M3Plugin(entry.path.clone()));
                                }
                                ui.add_space(4.0);
                            }
                        });
                }
            },
            |ui, inner_h| {
                render_m3_inspector(ui, inner_h, &selected_snapshot, &catalog, notice);
            },
        );
        self.selected = next_selected;

        if let Some((name, enabled)) = toggle_m3 {
            let prof = self.profiles.active_myth3_mut();
            let stem = Path::new(&name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.clone());
            prof.plugins
                .retain(|p| !p.eq_ignore_ascii_case(&name) && !p.eq_ignore_ascii_case(&stem));
            if enabled {
                prof.plugins.push(name);
            }
            profile_dirty = true;
        }
        if let Some((name, delta)) = move_m3 {
            let prof = self.profiles.active_myth3_mut();
            let stem = Path::new(&name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.clone());
            if move_ordered_list_item(&mut prof.plugins, &name, delta)
                || move_ordered_list_item(&mut prof.plugins, &stem, delta)
            {
                profile_dirty = true;
            }
        }
        if profile_dirty {
            self.save_profiles(config_dir, notice);
        }
    }

    fn render_profile_modal(
        &mut self,
        ctx: &egui::Context,
        config_dir: &Path,
        notice: &mut PluginsTabNotice,
    ) {
        let Some(modal) = self.profile_modal.clone() else {
            return;
        };

        match modal {
            ProfileModal::New {
                game,
                mut name_input,
            } => {
                let mut open = true;
                let mut submitted = false;
                egui::Window::new(format!("New {} Mod Profile", game_short_label(game)))
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        let palette = LauncherPalette::for_ui(ui);
                        ui.label("Profile name:");
                        let resp = ui.add_sized(
                            Vec2::new(300.0, 28.0),
                            egui::TextEdit::singleline(&mut name_input),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            submitted = true;
                        }
                        let trimmed = name_input.trim();
                        let dup = self
                            .profiles
                            .profile_names(game)
                            .iter()
                            .any(|n| n.eq_ignore_ascii_case(trimmed));
                        let valid = !trimmed.is_empty() && !dup;
                        if dup {
                            ui.label(
                                RichText::new("A profile with that name already exists.")
                                    .small()
                                    .color(palette.status_error_text),
                            );
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(valid, egui::Button::new("Create")).clicked() {
                                submitted = true;
                            }
                            if ui.button("Cancel").clicked() {
                                open = false;
                            }
                        });
                    });

                if submitted {
                    match self.profiles.create_profile(game, &name_input) {
                        Ok(created) => {
                            self.save_profiles(config_dir, notice);
                            notice.status = Some(format!("Created mod profile `{created}`"));
                            self.profile_modal = None;
                        }
                        Err(err) => {
                            notice.error = Some(err);
                            self.profile_modal = Some(ProfileModal::New { game, name_input });
                        }
                    }
                } else if open {
                    self.profile_modal = Some(ProfileModal::New { game, name_input });
                } else {
                    self.profile_modal = None;
                }
            }
            ProfileModal::Clone {
                game,
                source_name,
                mut name_input,
            } => {
                let mut open = true;
                let mut submitted = false;
                egui::Window::new(format!("Clone `{source_name}`"))
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        let palette = LauncherPalette::for_ui(ui);
                        ui.label("New profile name:");
                        let resp = ui.add_sized(
                            Vec2::new(300.0, 28.0),
                            egui::TextEdit::singleline(&mut name_input),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            submitted = true;
                        }
                        let trimmed = name_input.trim();
                        let dup = self
                            .profiles
                            .profile_names(game)
                            .iter()
                            .any(|n| n.eq_ignore_ascii_case(trimmed));
                        let valid = !trimmed.is_empty() && !dup;
                        if dup {
                            ui.label(
                                RichText::new("A profile with that name already exists.")
                                    .small()
                                    .color(palette.status_error_text),
                            );
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(valid, egui::Button::new("Clone")).clicked() {
                                submitted = true;
                            }
                            if ui.button("Cancel").clicked() {
                                open = false;
                            }
                        });
                    });

                if submitted {
                    match self.profiles.clone_profile(game, &source_name, &name_input) {
                        Ok(created) => {
                            self.save_profiles(config_dir, notice);
                            notice.status = Some(format!("Cloned profile to `{created}`"));
                            self.profile_modal = None;
                        }
                        Err(err) => {
                            notice.error = Some(err);
                            self.profile_modal = Some(ProfileModal::Clone {
                                game,
                                source_name,
                                name_input,
                            });
                        }
                    }
                } else if open {
                    self.profile_modal = Some(ProfileModal::Clone {
                        game,
                        source_name,
                        name_input,
                    });
                } else {
                    self.profile_modal = None;
                }
            }
            ProfileModal::Rename {
                game,
                old_name,
                mut name_input,
            } => {
                let mut open = true;
                let mut submitted = false;
                egui::Window::new(format!("Rename `{old_name}`"))
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        let palette = LauncherPalette::for_ui(ui);
                        ui.label(format!("Rename `{old_name}` to:"));
                        let resp = ui.add_sized(
                            Vec2::new(300.0, 28.0),
                            egui::TextEdit::singleline(&mut name_input),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            submitted = true;
                        }
                        let trimmed = name_input.trim();
                        let dup = self
                            .profiles
                            .profile_names(game)
                            .iter()
                            .any(|n| *n != old_name && n.eq_ignore_ascii_case(trimmed));
                        let valid = !trimmed.is_empty() && !dup;
                        if dup {
                            ui.label(
                                RichText::new("A profile with that name already exists.")
                                    .small()
                                    .color(palette.status_error_text),
                            );
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(valid, egui::Button::new("Rename")).clicked() {
                                submitted = true;
                            }
                            if ui.button("Cancel").clicked() {
                                open = false;
                            }
                        });
                    });

                if submitted {
                    match self.profiles.rename_profile(game, &old_name, &name_input) {
                        Ok(renamed) => {
                            self.save_profiles(config_dir, notice);
                            notice.status = Some(format!("Renamed profile to `{renamed}`"));
                            self.profile_modal = None;
                        }
                        Err(err) => {
                            notice.error = Some(err);
                            self.profile_modal = Some(ProfileModal::Rename {
                                game,
                                old_name,
                                name_input,
                            });
                        }
                    }
                } else if open {
                    self.profile_modal = Some(ProfileModal::Rename {
                        game,
                        old_name,
                        name_input,
                    });
                } else {
                    self.profile_modal = None;
                }
            }
            ProfileModal::ConfirmDelete { game, name } => {
                let mut open = true;
                let mut confirm = false;
                egui::Window::new("Delete Mod Profile")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        let palette = LauncherPalette::for_ui(ui);
                        ui.label(format!(
                            "Delete {} mod profile `{name}`?",
                            game_short_label(game)
                        ));
                        ui.label(
                            RichText::new("Plugin files on disk will not be modified or deleted.")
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
                    match self.profiles.delete_profile(game, &name) {
                        Ok(()) => {
                            self.save_profiles(config_dir, notice);
                            notice.status = Some(format!("Deleted mod profile `{name}`"));
                            self.profile_modal = None;
                        }
                        Err(err) => {
                            notice.error = Some(err);
                            self.profile_modal = None;
                        }
                    }
                } else if !open {
                    self.profile_modal = None;
                }
            }
        }
    }

    fn render_install_modal(&mut self, ctx: &egui::Context, notice: &mut PluginsTabNotice) {
        let Some(modal) = self.install_modal.as_mut() else {
            return;
        };

        let mut close_modal = false;
        let mut do_install = false;

        egui::Window::new("Install Mods & Archives")
            .collapsible(false)
            .resizable(true)
            .default_size(Vec2::new(660.0, 440.0))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                let palette = LauncherPalette::for_ui(ui);

                if !modal.errors.is_empty() {
                    egui::Frame::group(ui.style())
                        .fill(palette.error_banner_bg)
                        .stroke(Stroke::new(1.0, palette.error_banner_border))
                        .inner_margin(Margin::same(8))
                        .corner_radius(CornerRadius::same(6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for err in &modal.errors {
                                ui.label(
                                    RichText::new(err)
                                        .small()
                                        .color(palette.error_banner_text),
                                );
                            }
                        });
                    ui.add_space(6.0);
                }

                if modal.has_overwrites_selected() {
                    egui::Frame::group(ui.style())
                        .fill(palette.warn_banner_bg)
                        .stroke(Stroke::new(1.0, palette.warn_banner_border))
                        .inner_margin(Margin::same(8))
                        .corner_radius(CornerRadius::same(6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(
                                    "One or more selected plugins will overwrite an existing file with the same name.",
                                )
                                .small()
                                .color(palette.warn_banner_text),
                            );
                        });
                    ui.add_space(6.0);
                }

                if modal.items.is_empty() {
                    ui.label(
                        RichText::new("No installable Myth plugins were detected.")
                            .color(palette.muted_text),
                    );
                } else {
                    ui.label(
                        RichText::new(format!(
                            "Detected {} item(s). Review destination paths before installing:",
                            modal.items.len()
                        ))
                        .color(palette.secondary_text),
                    );
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("install_modal_items")
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for item in &mut modal.items {
                                egui::Frame::new()
                                    .fill(palette.card_bg)
                                    .stroke(Stroke::new(1.0, palette.card_border))
                                    .inner_margin(Margin::symmetric(8, 6))
                                    .corner_radius(CornerRadius::same(5))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.add_enabled(
                                                item.status.is_installable(),
                                                egui::Checkbox::without_text(&mut item.selected),
                                            );
                                            ui.label(
                                                RichText::new(&item.display_name)
                                                    .strong()
                                                    .color(palette.body_text),
                                            );
                                            pill_badge(
                                                ui,
                                                item.kind.label(),
                                                palette.card_bg,
                                                palette.card_border,
                                                palette.secondary_text,
                                            );
                                            match &item.status {
                                                InstallItemStatus::Ready => {
                                                    pill_badge(
                                                        ui,
                                                        "New",
                                                        palette.info_banner_bg,
                                                        palette.info_banner_border,
                                                        palette.info_banner_text,
                                                    );
                                                }
                                                InstallItemStatus::OverwriteExisting => {
                                                    pill_badge(
                                                        ui,
                                                        "Overwrite",
                                                        palette.warn_banner_bg,
                                                        palette.warn_banner_border,
                                                        palette.warn_banner_text,
                                                    );
                                                }
                                                InstallItemStatus::Blocked(_) => {
                                                    pill_badge(
                                                        ui,
                                                        "Blocked",
                                                        palette.error_banner_bg,
                                                        palette.error_banner_border,
                                                        palette.error_banner_text,
                                                    );
                                                }
                                            }
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format_bytes(item.file_size))
                                                            .small()
                                                            .color(palette.muted_text),
                                                    );
                                                },
                                            );
                                        });
                                        if let Some(target) = &item.target_path {
                                            ui.label(
                                                RichText::new(format!("-> {}", target.display()))
                                                    .small()
                                                    .monospace()
                                                    .color(palette.muted_text),
                                            );
                                        }
                                        if let InstallItemStatus::Blocked(reason) = &item.status {
                                            ui.label(
                                                RichText::new(reason)
                                                    .small()
                                                    .color(palette.status_error_text),
                                            );
                                        }
                                    });
                                ui.add_space(4.0);
                            }
                        });
                }

                if !modal.skipped_files.is_empty() {
                    ui.add_space(4.0);
                    ui.collapsing(
                        RichText::new(format!(
                            "Skipped {} non-plugin file(s) inside archive",
                            modal.skipped_files.len()
                        ))
                        .small()
                        .color(palette.muted_text),
                        |ui| {
                            for skipped in modal.skipped_files.iter().take(20) {
                                ui.label(
                                    RichText::new(skipped)
                                        .small()
                                        .monospace()
                                        .color(palette.muted_text),
                                );
                            }
                        },
                    );
                }

                ui.add_space(10.0);
                let count = modal.selected_installable_count();
                ui.horizontal(|ui| {
                    let install_btn = egui::Button::new(
                        RichText::new(format!("Install Selected ({count})"))
                            .strong()
                            .color(palette.play_enabled_text),
                    )
                    .fill(palette.play_enabled_bg);
                    if ui.add_enabled(count > 0, install_btn).clicked() {
                        do_install = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close_modal = true;
                    }
                });
            });

        if do_install {
            let outcome = modal.execute_install();
            self.install_modal = None;
            self.invalidate_caches();
            notice.catalog_changed = true;
            if !outcome.errors.is_empty() {
                notice.error = Some(outcome.errors.join("; "));
            }
            if !outcome.installed.is_empty() {
                let n = outcome.installed.len();
                notice.status = Some(if n == 1 {
                    format!(
                        "Installed `{}`.",
                        outcome.installed[0]
                            .1
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    )
                } else {
                    format!("Installed {n} plugin files.")
                });
            }
        } else if close_modal {
            self.install_modal = None;
        }
    }
}

enum Myth2QuickAssign {
    Interface(String),
    Formations(String),
    Camera(String),
    Metaserver(String),
}

fn split_list_and_inspector(
    ui: &mut egui::Ui,
    palette: &LauncherPalette,
    render_list: impl FnOnce(&mut egui::Ui, f32),
    render_inspector: impl FnOnce(&mut egui::Ui, f32),
) {
    let avail_w = ui.available_width();
    let gap = 10.0;
    let inspector_w = (avail_w * 0.34).clamp(260.0, 420.0);
    let list_w = (avail_w - inspector_w - gap).max(260.0);
    let pane_h = (ui.available_height() - 6.0).clamp(320.0, 760.0);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(
            Vec2::new(list_w, pane_h),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                ui.set_min_size(Vec2::new(list_w, pane_h));
                ui.set_max_width(list_w);
                egui::Frame::group(ui.style())
                    .fill(palette.card_bg)
                    .stroke(Stroke::new(1.0, palette.card_border))
                    .inner_margin(Margin::same(8))
                    .corner_radius(CornerRadius::same(8))
                    .show(ui, |ui| {
                        let inner_h = (pane_h - 18.0).max(280.0);
                        ui.set_width(ui.available_width());
                        ui.set_min_height(inner_h);
                        render_list(ui, inner_h);
                    });
            },
        );
        ui.allocate_ui_with_layout(
            Vec2::new(inspector_w, pane_h),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                ui.set_min_size(Vec2::new(inspector_w, pane_h));
                ui.set_max_width(inspector_w);
                egui::Frame::group(ui.style())
                    .fill(palette.card_bg)
                    .stroke(Stroke::new(1.0, palette.card_border))
                    .inner_margin(Margin::same(10))
                    .corner_radius(CornerRadius::same(8))
                    .show(ui, |ui| {
                        let inner_h = (pane_h - 22.0).max(280.0);
                        ui.set_width(ui.available_width());
                        ui.set_min_height(inner_h);
                        render_inspector(ui, inner_h);
                    });
            },
        );
    });
}

fn render_myth2_inspector(
    ui: &mut egui::Ui,
    height: f32,
    selected: Option<&Myth2PluginInfo>,
    quick_assign: &mut Option<Myth2QuickAssign>,
    notice: &mut PluginsTabNotice,
) {
    let palette = LauncherPalette::for_ui(ui);
    egui::ScrollArea::vertical()
        .id_salt("myth2_inspector_scroll")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let Some(info) = selected else {
                render_empty_inspector(ui, &palette);
                return;
            };

            ui.label(
                RichText::new(&info.plugin_name)
                    .size(15.0)
                    .strong()
                    .color(palette.heading_text),
            );
            ui.label(
                RichText::new(&info.file_name)
                    .small()
                    .monospace()
                    .color(palette.muted_text),
            );
            ui.add_space(6.0);

            ui.horizontal_wrapped(|ui| {
                pill_badge(
                    ui,
                    info.kind.label(),
                    palette.info_banner_bg,
                    palette.info_banner_border,
                    palette.info_banner_text,
                );
                let src_text = match info.source {
                    PluginSource::Installed => "Installed",
                    PluginSource::Downloaded => "Downloaded",
                };
                pill_badge(
                    ui,
                    src_text,
                    palette.card_bg,
                    palette.card_border,
                    palette.secondary_text,
                );
            });

            if !info.missing_dependencies.is_empty() {
                ui.add_space(8.0);
                egui::Frame::group(ui.style())
                    .fill(palette.error_banner_bg)
                    .stroke(Stroke::new(1.0, palette.error_banner_border))
                    .inner_margin(Margin::same(8))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Missing Required Dependencies")
                                .small()
                                .strong()
                                .color(palette.error_banner_text),
                        );
                        for dep in &info.missing_dependencies {
                            ui.label(
                                RichText::new(format!("• {dep}"))
                                    .small()
                                    .color(palette.error_banner_detail_text),
                            );
                        }
                    });
            }

            ui.add_space(8.0);
            egui::Grid::new("m2_inspector_meta")
                .num_columns(2)
                .spacing([10.0, 4.0])
                .show(ui, |ui| {
                    meta_row(ui, "Version", &info.version.to_string(), &palette);
                    meta_row(
                        ui,
                        "Checksum",
                        &format!("0x{:08x}", info.checksum),
                        &palette,
                    );
                    meta_row(ui, "Size", &format_bytes(info.file_size), &palette);
                    meta_row(
                        ui,
                        "Header Type",
                        &format!("Type {}", info.header_type),
                        &palette,
                    );
                });

            if !info.required_plugins.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Dependencies")
                        .small()
                        .strong()
                        .color(palette.heading_text),
                );
                for dep in &info.required_plugins {
                    let missing = info
                        .missing_dependencies
                        .iter()
                        .any(|m| m.eq_ignore_ascii_case(dep));
                    let (prefix, color) = if missing {
                        ("Missing: ", palette.status_error_text)
                    } else {
                        ("OK: ", palette.status_ok_text)
                    };
                    ui.label(RichText::new(format!("{prefix}{dep}")).small().color(color));
                }
            }

            if !info.entry_names.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("Maps ({})", info.map_count))
                        .small()
                        .strong()
                        .color(palette.heading_text),
                );
                for name in info.entry_names.iter().take(12) {
                    ui.label(
                        RichText::new(format!("• {name}"))
                            .small()
                            .color(palette.secondary_text),
                    );
                }
                if info.entry_names.len() > 12 {
                    ui.label(
                        RichText::new(format!("+ {} more map(s)", info.entry_names.len() - 12))
                            .small()
                            .italics()
                            .color(palette.muted_text),
                    );
                }
            }

            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                match info.kind {
                    Myth2PluginKind::Interface if ui.button("Use as Interface").clicked() => {
                        *quick_assign = Some(Myth2QuickAssign::Interface(info.plugin_name.clone()));
                    }
                    Myth2PluginKind::AddonFormations
                        if ui.button("Use as Formations").clicked() =>
                    {
                        *quick_assign =
                            Some(Myth2QuickAssign::Formations(info.plugin_name.clone()));
                    }
                    Myth2PluginKind::AddonCamera if ui.button("Use as Camera").clicked() => {
                        *quick_assign = Some(Myth2QuickAssign::Camera(info.plugin_name.clone()));
                    }
                    Myth2PluginKind::Metaserver if ui.button("Use as Metaserver").clicked() => {
                        *quick_assign =
                            Some(Myth2QuickAssign::Metaserver(info.plugin_name.clone()));
                    }
                    _ => {}
                }
                if let Some(parent) = info.path.parent()
                    && ui.button("Open Folder").clicked()
                    && let Err(err) = open_in_os(parent)
                {
                    notice.error = Some(err);
                }
            });
        });
}

fn render_tfl_inspector(
    ui: &mut egui::Ui,
    height: f32,
    selected: &Option<SelectedItem>,
    catalog: &TflPluginCatalog,
    notice: &mut PluginsTabNotice,
) {
    let palette = LauncherPalette::for_ui(ui);
    egui::ScrollArea::vertical()
        .id_salt("tfl_inspector_scroll")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| match selected {
            Some(SelectedItem::TflEnhancement(path)) => {
                let Some(pack) = catalog.enhancement_packs.iter().find(|p| &p.path == path) else {
                    render_empty_inspector(ui, &palette);
                    return;
                };
                ui.label(
                    RichText::new(&pack.plugin_name)
                        .size(15.0)
                        .strong()
                        .color(palette.heading_text),
                );
                ui.label(
                    RichText::new(&pack.file_name)
                        .small()
                        .monospace()
                        .color(palette.muted_text),
                );
                ui.add_space(6.0);
                let src = match pack.source {
                    TflEnhancementSource::TflDir => "TFL plugins/",
                    TflEnhancementSource::Myth2Fallback => "Myth II plugins/ fallback",
                };
                pill_badge(
                    ui,
                    pack.kind.label(),
                    palette.info_banner_bg,
                    palette.info_banner_border,
                    palette.info_banner_text,
                );
                ui.add_space(8.0);
                egui::Grid::new("tfl_enh_meta")
                    .num_columns(2)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        meta_row(ui, "Source", src, &palette);
                        meta_row(ui, "Version", &pack.version.to_string(), &palette);
                        meta_row(
                            ui,
                            "Checksum",
                            &format!("0x{:08x}", pack.checksum),
                            &palette,
                        );
                        meta_row(ui, "Size", &format_bytes(pack.file_size), &palette);
                    });
                if let Some(parent) = pack.path.parent() {
                    ui.add_space(10.0);
                    if ui.button("Open Folder").clicked()
                        && let Err(err) = open_in_os(parent)
                    {
                        notice.error = Some(err);
                    }
                }
            }
            Some(SelectedItem::TflGor(path)) => {
                let Some(gor) = catalog.gor_files.iter().find(|g| &g.path == path) else {
                    render_empty_inspector(ui, &palette);
                    return;
                };
                ui.label(
                    RichText::new(&gor.file_name)
                        .size(15.0)
                        .strong()
                        .color(palette.heading_text),
                );
                if !gor.archive_name.is_empty() {
                    ui.label(
                        RichText::new(&gor.archive_name)
                            .small()
                            .monospace()
                            .color(palette.muted_text),
                    );
                }
                ui.add_space(6.0);
                pill_badge(
                    ui,
                    if gor.is_stock {
                        "Stock TFL Archive"
                    } else {
                        "Custom .gor Archive"
                    },
                    palette.info_banner_bg,
                    palette.info_banner_border,
                    palette.info_banner_text,
                );
                ui.add_space(8.0);
                egui::Grid::new("tfl_gor_meta")
                    .num_columns(2)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        meta_row(ui, "Tags", &gor.tag_count.to_string(), &palette);
                        meta_row(ui, "Size", &format_bytes(gor.file_size), &palette);
                    });
                if let Some(parent) = gor.path.parent() {
                    ui.add_space(10.0);
                    if ui.button("Open Folder").clicked()
                        && let Err(err) = open_in_os(parent)
                    {
                        notice.error = Some(err);
                    }
                }
            }
            _ => render_empty_inspector(ui, &palette),
        });
}

fn render_m3_inspector(
    ui: &mut egui::Ui,
    height: f32,
    selected: &Option<SelectedItem>,
    catalog: &M3PluginCatalog,
    notice: &mut PluginsTabNotice,
) {
    let palette = LauncherPalette::for_ui(ui);
    egui::ScrollArea::vertical()
        .id_salt("m3_inspector_scroll")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| match selected {
                    Some(SelectedItem::M3Patch(path)) => {
                        ui.label(
                            RichText::new("ffPatch.tag")
                                .size(15.0)
                                .strong()
                                .color(palette.heading_text),
                        );
                        ui.add_space(6.0);
                        pill_badge(
                            ui,
                            "Protected Base Patch",
                            palette.info_banner_bg,
                            palette.info_banner_border,
                            palette.info_banner_text,
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(
                                "Myth III's base patch archive is loaded automatically and cannot be disabled or overwritten.",
                            )
                            .small()
                            .color(palette.secondary_text),
                        );
                        if let Some(parent) = path.parent() {
                            ui.add_space(10.0);
                            if ui.button("Open Folder").clicked()
                                && let Err(err) = open_in_os(parent)
                            {
                                notice.error = Some(err);
                            }
                        }
                    }
                    Some(SelectedItem::M3Plugin(path)) => {
                        let Some(entry) = catalog.plugins.iter().find(|p| &p.path == path) else {
                            render_empty_inspector(ui, &palette);
                            return;
                        };
                        let title = if entry.header_name.is_empty() {
                            entry.file_name.as_str()
                        } else {
                            entry.header_name.as_str()
                        };
                        ui.label(
                            RichText::new(title)
                                .size(15.0)
                                .strong()
                                .color(palette.heading_text),
                        );
                        ui.label(
                            RichText::new(&entry.file_name)
                                .small()
                                .monospace()
                                .color(palette.muted_text),
                        );
                        ui.add_space(6.0);
                        pill_badge(
                            ui,
                            "Myth III Plugin (.tag)",
                            palette.info_banner_bg,
                            palette.info_banner_border,
                            palette.info_banner_text,
                        );
                        ui.add_space(8.0);
                        egui::Grid::new("m3_plugin_meta")
                            .num_columns(2)
                            .spacing([10.0, 4.0])
                            .show(ui, |ui| {
                                meta_row(ui, "Version", &entry.version.to_string(), &palette);
                                meta_row(
                                    ui,
                                    "Checksum",
                                    &format!("0x{:08x}", entry.checksum),
                                    &palette,
                                );
                                meta_row(ui, "Size", &format_bytes(entry.file_size), &palette);
                                meta_row(ui, "Maps", &entry.map_count.to_string(), &palette);
                            });

                        if !entry.map_names.is_empty() {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Maps")
                                    .small()
                                    .strong()
                                    .color(palette.heading_text),
                            );
                            for name in entry.map_names.iter().take(12) {
                                ui.label(
                                    RichText::new(format!("• {name}"))
                                        .small()
                                        .color(palette.secondary_text),
                                );
                            }
                            if entry.map_names.len() > 12 {
                                ui.label(
                                    RichText::new(format!(
                                        "+ {} more map(s)",
                                        entry.map_names.len() - 12
                                    ))
                                    .small()
                                    .italics()
                                    .color(palette.muted_text),
                                );
                            }
                        }

                        if let Some(parent) = entry.path.parent() {
                            ui.add_space(10.0);
                            if ui.button("Open Folder").clicked()
                                && let Err(err) = open_in_os(parent)
                            {
                                notice.error = Some(err);
                            }
                        }
                    }
                    _ => render_empty_inspector(ui, &palette),
                });
}

fn render_empty_inspector(ui: &mut egui::Ui, palette: &LauncherPalette) {
    ui.label(
        RichText::new("Inspector")
            .size(14.0)
            .strong()
            .color(palette.heading_text),
    );
    ui.add_space(6.0);
    ui.label(
        RichText::new(
            "Select any plugin on the left to inspect its version, checksum, dependencies, and map list.",
        )
        .small()
        .color(palette.secondary_text),
    );
    ui.add_space(8.0);
    ui.label(
        RichText::new(
            "Tip: Drag and drop .zip packs, Myth II plugins, TFL .gor archives, or Myth III .tag files onto this window to install them.",
        )
        .small()
        .color(palette.muted_text),
    );
}

fn meta_row(ui: &mut egui::Ui, key: &str, value: &str, palette: &LauncherPalette) {
    ui.label(RichText::new(key).small().color(palette.muted_text));
    ui.label(
        RichText::new(value)
            .small()
            .monospace()
            .color(palette.body_text),
    );
    ui.end_row();
}

fn pill_badge(
    ui: &mut egui::Ui,
    text: &str,
    bg: egui::Color32,
    border: egui::Color32,
    fg: egui::Color32,
) -> egui::Response {
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, border))
        .inner_margin(Margin::symmetric(6, 2))
        .corner_radius(CornerRadius::same(4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(fg));
        })
        .response
}

fn render_addon_row_pill(
    ui: &mut egui::Ui,
    active: bool,
    choice: &AddonChoice,
    palette: &LauncherPalette,
) {
    if active {
        pill_badge(
            ui,
            "Active",
            palette.selected_badge_bg,
            palette.selected_badge_border,
            palette.selected_badge_text,
        );
    } else if matches!(choice, AddonChoice::Auto) {
        pill_badge(
            ui,
            "Auto",
            palette.info_banner_bg,
            palette.info_banner_border,
            palette.info_banner_text,
        );
    } else {
        pill_badge(
            ui,
            "Off",
            palette.card_bg,
            palette.card_border,
            palette.muted_text,
        );
    }
}

fn addon_choice_combo(
    ui: &mut egui::Ui,
    id: &str,
    width: f32,
    current: &mut AddonChoice,
    installed: &[String],
) -> bool {
    let mut changed = false;
    let selected_label = match current {
        AddonChoice::Auto => "Auto".to_owned(),
        AddonChoice::Stock => "Stock (Disable Add-on)".to_owned(),
        AddonChoice::Named(name) => name.clone(),
    };
    egui::ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(selected_label)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(*current == AddonChoice::Auto, "Auto")
                .clicked()
                && *current != AddonChoice::Auto
            {
                *current = AddonChoice::Auto;
                changed = true;
            }
            if ui
                .selectable_label(*current == AddonChoice::Stock, "Stock (Disable Add-on)")
                .clicked()
                && *current != AddonChoice::Stock
            {
                *current = AddonChoice::Stock;
                changed = true;
            }
            for name in installed {
                let is_sel =
                    matches!(current, AddonChoice::Named(n) if n.eq_ignore_ascii_case(name));
                if ui.selectable_label(is_sel, name).clicked() && !is_sel {
                    *current = AddonChoice::Named(name.clone());
                    changed = true;
                }
            }
        });
    changed
}

fn m3_plugin_order_index(enabled_list: &[String], entry: &M3PluginCatalogEntry) -> Option<usize> {
    enabled_list.iter().position(|p| {
        p.eq_ignore_ascii_case(&entry.file_name) || p.eq_ignore_ascii_case(&entry.stem)
    })
}

fn contains_ci(list: &[String], needle: &str) -> bool {
    list.iter().any(|item| item.eq_ignore_ascii_case(needle))
}

fn find_ci_index(list: &[String], needle: &str) -> Option<usize> {
    list.iter()
        .position(|item| item.eq_ignore_ascii_case(needle))
}

pub fn set_disabled_flag(disabled_list: &mut Vec<String>, name: &str, disabled: bool) {
    disabled_list.retain(|item| !item.eq_ignore_ascii_case(name));
    if disabled {
        disabled_list.push(name.to_owned());
    }
}

pub fn set_ordered_list_member(list: &mut Vec<String>, name: &str, enabled: bool) {
    let exists = contains_ci(list, name);
    if enabled && !exists {
        list.push(name.to_owned());
    } else if !enabled && exists {
        list.retain(|item| !item.eq_ignore_ascii_case(name));
    }
}

pub fn move_ordered_list_item(list: &mut [String], name: &str, delta: i32) -> bool {
    let Some(idx) = find_ci_index(list, name) else {
        return false;
    };
    let target = if delta < 0 {
        idx.checked_sub(1)
    } else if delta > 0 && idx + 1 < list.len() {
        Some(idx + 1)
    } else {
        None
    };
    let Some(next) = target else {
        return false;
    };
    list.swap(idx, next);
    true
}

fn suggest_profile_clone_name(source: &str, existing: &[String]) -> String {
    let base = format!("{source} Copy");
    if !existing.iter().any(|n| n.eq_ignore_ascii_case(&base)) {
        return base;
    }
    for n in 2..=99 {
        let candidate = format!("{source} Copy {n}");
        if !existing.iter().any(|e| e.eq_ignore_ascii_case(&candidate)) {
            return candidate;
        }
    }
    format!("{source} Custom")
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_list_toggle_and_reorder_helpers() {
        let mut packs = Vec::new();
        set_ordered_list_member(&mut packs, "Detail Pack", true);
        set_ordered_list_member(&mut packs, "HD Sprites", true);
        set_ordered_list_member(&mut packs, "detail pack", true);
        assert_eq!(packs, vec!["Detail Pack", "HD Sprites"]);

        assert!(move_ordered_list_item(&mut packs, "HD Sprites", -1));
        assert_eq!(packs, vec!["HD Sprites", "Detail Pack"]);
        assert!(!move_ordered_list_item(&mut packs, "HD Sprites", -1));

        assert!(move_ordered_list_item(&mut packs, "HD Sprites", 1));
        assert_eq!(packs, vec!["Detail Pack", "HD Sprites"]);
        assert!(!move_ordered_list_item(&mut packs, "HD Sprites", 1));

        set_ordered_list_member(&mut packs, "detail pack", false);
        assert_eq!(packs, vec!["HD Sprites"]);
    }

    #[test]
    fn disabled_flag_helper_is_case_insensitive_and_deduplicated() {
        let mut disabled = Vec::new();
        set_disabled_flag(&mut disabled, "Chimera", true);
        set_disabled_flag(&mut disabled, "chimera", true);
        assert_eq!(disabled, vec!["chimera"]);

        set_disabled_flag(&mut disabled, "CHIMERA", false);
        assert!(disabled.is_empty());
    }
}
