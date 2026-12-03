use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use egui::{Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use mandrake_session::{
    CutsceneFilterPref, EnhancedWaterPref, FogPref, FpsCapPref, HdrPref, MenuArtPref,
    PreferencesState, SamplingPref, SpriteFilterPref, TflSelectionPref, TflSoundRulesPref,
    TflStatusBarPref, UiFilterPref, UiScalePref,
};
use mandrake_tag::tfl::Game;

use crate::controls::{
    ActionGroup, CapsLockOption, ControlAction, ControlsProfile, ControlsSet,
    HorizMouseMovementOption, KeyBinding, KeyModifiers, LayoutPreset, MouseWheelOption, MythKey,
    RightClickOption, binding_from_egui_key, egui_key_to_myth_key, format_binding_list,
    is_egui_modifier_key,
};
use crate::folders::{FolderValidation, GlobalGameFolders, game_label, game_short_label};
use crate::launch::{
    LaunchOutcome, LaunchSpec, build_launch_command, resolve_mandrake_binary,
    run_mandrake_blocking, split_extra_args,
};
use crate::launcher_state::LauncherState;
use crate::os_integration::{open_in_os, pick_folder};
use crate::per_map::{
    AppendBlockResult, MapCatalogCache, MapEntry, PerMapBlockKind, PerMapError, PerMapGame,
    append_map_block, shipped_per_map_defaults, validate_per_map_toml,
};
use crate::png_out::write_rgba_png;
use crate::presets::{PresetId, PresetStore, ShippedPreset, validate_custom_name};
use crate::toml_patch::{RESOLUTION_SCALE_MAX, RESOLUTION_SCALE_MIN, ReverbPref, SoundAudioPrefs};

const ALL_GAMES: [Game; 3] = [Game::Myth2, Game::Tfl, Game::Myth3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LauncherTab {
    GamesAndFolders,
    Display,
    Audio,
    Interface,
    Controls,
    PerMapOptions,
    Advanced,
}

impl LauncherTab {
    pub const ALL: [Self; 7] = [
        Self::GamesAndFolders,
        Self::Display,
        Self::Audio,
        Self::Interface,
        Self::Controls,
        Self::PerMapOptions,
        Self::Advanced,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::GamesAndFolders => "Games & Folders",
            Self::Display => "Display",
            Self::Audio => "Audio",
            Self::Interface => "Interface",
            Self::Controls => "Controls",
            Self::PerMapOptions => "Per-Map Options",
            Self::Advanced => "Advanced",
        }
    }

    pub const fn capture_filename(self) -> &'static str {
        match self {
            Self::GamesAndFolders => "01_games.png",
            Self::Display => "02_display.png",
            Self::Audio => "03_audio.png",
            Self::Interface => "04_interface.png",
            Self::Controls => "05_controls.png",
            Self::PerMapOptions => "06_per_map.png",
            Self::Advanced => "07_advanced.png",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeyCaptureState {
    profile: ControlsProfile,
    action: ControlAction,
    pending_modifier: Option<MythKey>,
}

#[derive(Clone, Debug)]
enum ModalDialog {
    ClonePreset {
        name_input: String,
        save_pending_edits: bool,
    },
    RenamePreset {
        old_name: String,
        new_name: String,
    },
    ConfirmDelete {
        name: String,
    },
    ShippedPerMapDefaults,
}

type CaptureSlot = Arc<Mutex<Option<Result<(), String>>>>;

#[derive(Clone, Debug)]
struct CaptureScript {
    out_dir: PathBuf,
    tab_index: usize,
    settle_frames: u8,
    pending_save: Option<CaptureSlot>,
}

impl CaptureScript {
    fn new(out_dir: PathBuf) -> Self {
        Self {
            out_dir,
            tab_index: 0,
            settle_frames: 3,
            pending_save: None,
        }
    }
}

pub struct LauncherApp {
    config_dir: PathBuf,
    mandrake_bin: PathBuf,
    folders: GlobalGameFolders,
    folder_inputs: [String; 3],
    store: PresetStore,
    state: LauncherState,

    active_tab: LauncherTab,
    prefs: PreferencesState,
    resolution_scale_pct: u16,
    sound_audio: SoundAudioPrefs,
    controls: ControlsSet,
    controls_profile: ControlsProfile,
    controls_search: String,
    key_capture: Option<KeyCaptureState>,
    shipped_modified: bool,

    per_map_text: String,
    saved_per_map_text: String,
    per_map_validation: Result<(), PerMapError>,
    map_catalog: MapCatalogCache,
    interface_plugins_cache: (Option<PathBuf>, Vec<String>),
    per_map_game: PerMapGame,
    per_map_block_kind: PerMapBlockKind,
    per_map_selected_id: Option<String>,
    per_map_search: String,
    per_map_add_notice: Option<(bool, String)>,

    shipped_per_map_reference: String,

    modal: Option<ModalDialog>,
    status_notice: Option<String>,
    error_notice: Option<String>,
    launch_error: Option<LaunchErrorBanner>,

    running_rx: Option<Receiver<LaunchOutcome>>,
    picker_rx: Option<Receiver<(Game, Option<PathBuf>)>>,

    capture: Option<CaptureScript>,
}

#[derive(Clone, Debug)]
struct LaunchErrorBanner {
    summary: String,
    stderr_tail: String,
}

impl LauncherApp {
    pub fn new(config_dir: PathBuf, capture_dir: Option<PathBuf>) -> Self {
        let mandrake_bin = resolve_mandrake_binary();
        let folders = GlobalGameFolders::load(&config_dir);
        let store = PresetStore::discover(config_dir.clone());
        let mut state = LauncherState::load(&config_dir);
        let startup_preset = state.startup_preset();
        state.preset = if store.exists(&startup_preset) {
            startup_preset
        } else {
            PresetId::default()
        };

        let loaded = store.load(&state.preset).unwrap_or_else(|_| {
            state.preset = PresetId::default();
            store
                .load(&state.preset)
                .expect("shipped preset template is valid TOML")
        });

        let folder_inputs = [
            folders
                .effective_dir(Game::Myth2)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            folders
                .effective_dir(Game::Tfl)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            folders
                .effective_dir(Game::Myth3)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ];

        let per_map_validation = validate_per_map_toml(&loaded.per_map_toml);
        let controls_profile = ControlsProfile::for_game(state.game);
        let per_map_game = PerMapGame::for_game(state.game);

        Self {
            config_dir,
            mandrake_bin,
            folders,
            folder_inputs,
            store,
            state,
            active_tab: LauncherTab::GamesAndFolders,
            prefs: loaded.preferences,
            resolution_scale_pct: loaded.resolution_scale_pct,
            sound_audio: loaded.audio,
            controls: loaded.controls,
            controls_profile,
            controls_search: String::new(),
            key_capture: None,
            shipped_modified: false,
            per_map_text: loaded.per_map_toml.clone(),
            saved_per_map_text: loaded.per_map_toml,
            per_map_validation,
            map_catalog: MapCatalogCache::default(),
            interface_plugins_cache: (None, Vec::new()),
            per_map_game,
            per_map_block_kind: PerMapBlockKind::Fog,
            per_map_selected_id: None,
            per_map_search: String::new(),
            per_map_add_notice: None,
            shipped_per_map_reference: shipped_per_map_defaults(),
            modal: None,
            status_notice: None,
            error_notice: None,
            launch_error: None,
            running_rx: None,
            picker_rx: None,
            capture: capture_dir.map(CaptureScript::new),
        }
    }

    pub fn configure_style(ctx: &egui::Context) {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(20, 22, 27);
        visuals.window_fill = Color32::from_rgb(26, 29, 36);
        visuals.extreme_bg_color = Color32::from_rgb(14, 16, 20);
        visuals.faint_bg_color = Color32::from_rgb(28, 31, 39);
        visuals.selection.bg_fill = Color32::from_rgb(48, 102, 178);
        visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(35, 39, 48);
        visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(32, 36, 44);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(46, 52, 65);
        visuals.widgets.active.bg_fill = Color32::from_rgb(56, 65, 82);
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(48, 53, 64));
        ctx.set_visuals(visuals);

        let mut style = (*ctx.global_style()).clone();
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        style.spacing.slider_width = 180.0;
        ctx.set_global_style(style);
    }

    fn game_index(game: Game) -> usize {
        match game {
            Game::Myth2 => 0,
            Game::Tfl => 1,
            Game::Myth3 => 2,
        }
    }

    fn sync_folder_input(&mut self, game: Game) {
        let idx = Self::game_index(game);
        self.folder_inputs[idx] = self
            .folders
            .effective_dir(game)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
    }

    fn save_launcher_state(&mut self) {
        if let Err(e) = self.state.save(&self.config_dir) {
            self.error_notice = Some(format!("Failed to save launcher.toml: {e}"));
        }
    }

    fn resolved_default_preset(&self, game: Game) -> PresetId {
        let candidate = self.state.default_preset_for(game);
        if self.store.exists(&candidate) {
            candidate
        } else {
            PresetId::default()
        }
    }

    fn set_game_default_preset(&mut self, game: Game, preset: PresetId) {
        self.state.set_default_preset(game, preset.clone());
        let label = preset.display_name();
        if self.state.game == game && (self.state.preset != preset || self.shipped_modified) {
            self.select_preset(preset);
        } else {
            self.save_launcher_state();
        }
        self.status_notice = Some(format!(
            "Set `{label}` as default preset for {}",
            game_short_label(game)
        ));
    }

    fn select_game(&mut self, game: Game) {
        if self.state.game != game {
            self.state.game = game;
            self.controls_profile = ControlsProfile::for_game(game);
            if matches!(game, Game::Myth2 | Game::Tfl) {
                let next_pm = PerMapGame::for_game(game);
                if self.per_map_game != next_pm {
                    self.per_map_game = next_pm;
                    self.per_map_selected_id = None;
                    self.per_map_search.clear();
                    self.per_map_add_notice = None;
                }
            }
            self.key_capture = None;
            self.launch_error = None;
            let default_preset = self.resolved_default_preset(game);
            if default_preset != self.state.preset || self.shipped_modified {
                self.select_preset(default_preset);
            } else {
                self.save_launcher_state();
            }
        }
    }

    fn select_preset(&mut self, id: PresetId) {
        match self.store.load(&id) {
            Ok(loaded) => {
                self.state.preset = id;
                self.prefs = loaded.preferences;
                self.resolution_scale_pct = loaded.resolution_scale_pct;
                self.sound_audio = loaded.audio;
                self.controls = loaded.controls;
                self.key_capture = None;
                self.shipped_modified = false;
                self.per_map_text = loaded.per_map_toml.clone();
                self.saved_per_map_text = loaded.per_map_toml;
                self.per_map_validation = validate_per_map_toml(&self.per_map_text);
                self.per_map_add_notice = None;
                self.error_notice = None;
                self.save_launcher_state();
            }
            Err(e) => {
                self.error_notice = Some(format!("Could not load preset: {e}"));
            }
        }
    }

    fn on_preferences_edited(&mut self) {
        self.status_notice = None;
        self.error_notice = None;
        match &self.state.preset {
            PresetId::Shipped(_) => {
                self.shipped_modified = true;
            }
            PresetId::Custom(name) => {
                let name = name.clone();
                match self.store.save_custom_preferences_with_audio(
                    &name,
                    &self.prefs,
                    self.resolution_scale_pct,
                    self.sound_audio,
                ) {
                    Ok(_) => {
                        self.status_notice = Some(format!("Saved changes to `{name}`"));
                    }
                    Err(e) => {
                        self.error_notice = Some(format!("Failed to save `{name}`: {e}"));
                    }
                }
            }
        }
    }

    fn on_controls_edited(&mut self, profile: ControlsProfile) {
        self.status_notice = None;
        self.error_notice = None;
        match &self.state.preset {
            PresetId::Shipped(_) => {
                self.shipped_modified = true;
            }
            PresetId::Custom(name) => {
                let name = name.clone();
                let cfg = self.controls.profile(profile).clone();
                match self.store.save_custom_controls(&name, &cfg) {
                    Ok(_) => {
                        self.status_notice = Some(format!("Saved controls to `{name}`"));
                    }
                    Err(e) => {
                        self.error_notice = Some(format!("Failed to save `{name}`: {e}"));
                    }
                }
            }
        }
    }

    fn per_map_is_dirty(&self) -> bool {
        self.per_map_text != self.saved_per_map_text
    }

    fn save_per_map_edits(&mut self) -> bool {
        let Some(name) = self.state.preset.custom_name().map(str::to_owned) else {
            return false;
        };
        self.per_map_validation = validate_per_map_toml(&self.per_map_text);
        if self.per_map_validation.is_err() {
            return false;
        }
        match self.store.save_custom_per_map(&name, &self.per_map_text) {
            Ok(_) => {
                self.saved_per_map_text = self.per_map_text.clone();
                self.status_notice = Some(format!("Saved per-map options to `{name}`"));
                self.error_notice = None;
                true
            }
            Err(err) => {
                self.per_map_validation = Err(err);
                false
            }
        }
    }

    fn launch_preview_result(&self) -> Result<String, String> {
        let conf_path = self.store.preview_conf_path(&self.state.preset);
        let placeholder_dir = PathBuf::from("<game-data-folder>");
        let game_dir = self
            .folders
            .effective_dir(self.state.game)
            .unwrap_or(placeholder_dir.as_path());
        let cmd = build_launch_command(&LaunchSpec {
            binary: &self.mandrake_bin,
            game: self.state.game,
            game_dir,
            conf_path: &conf_path,
            extra_args: &self.state.extra_args,
        })?;
        Ok(cmd.display_command())
    }

    fn can_play(&self) -> Result<(), String> {
        if self.running_rx.is_some() {
            return Err("Mandrake is already running".to_owned());
        }
        match self.folders.validation(self.state.game) {
            FolderValidation::Valid { .. } => {}
            FolderValidation::Unconfigured => {
                return Err(format!(
                    "Configure your {} data folder in Games & Folders before playing.",
                    game_label(self.state.game)
                ));
            }
            FolderValidation::Invalid { hint } => {
                return Err(format!(
                    "{} folder is invalid ({hint}). Fix it in Games & Folders before playing.",
                    game_short_label(self.state.game)
                ));
            }
        }
        if self.shipped_modified {
            return Err(
                "Shipped preset has unsaved edits. Save as a custom preset or discard changes first."
                    .to_owned(),
            );
        }
        if self.state.preset.custom_name().is_some()
            && self.per_map_is_dirty()
            && self.per_map_validation.is_err()
        {
            return Err("Fix the TOML error in Per-Map Options before launching.".to_owned());
        }
        split_extra_args(&self.state.extra_args)?;
        Ok(())
    }

    fn trigger_play(&mut self, ctx: &egui::Context) {
        if let Err(reason) = self.can_play() {
            self.error_notice = Some(reason);
            return;
        }
        if self.state.preset.custom_name().is_some()
            && self.per_map_is_dirty()
            && !self.save_per_map_edits()
        {
            return;
        }
        let conf_path = match self.store.materialize_for_launch(&self.state.preset) {
            Ok(p) => p,
            Err(e) => {
                self.error_notice = Some(format!("Cannot prepare preset file: {e}"));
                return;
            }
        };
        let Some(game_dir) = self.folders.effective_dir(self.state.game) else {
            return;
        };
        let cmd = match build_launch_command(&LaunchSpec {
            binary: &self.mandrake_bin,
            game: self.state.game,
            game_dir,
            conf_path: &conf_path,
            extra_args: &self.state.extra_args,
        }) {
            Ok(cmd) => cmd,
            Err(e) => {
                self.error_notice = Some(e);
                return;
            }
        };

        self.launch_error = None;
        self.error_notice = None;
        self.status_notice = Some(format!("Running {}...", game_short_label(self.state.game)));
        self.save_launcher_state();

        let (tx, rx) = mpsc::channel();
        self.running_rx = Some(rx);
        let repaint_ctx = ctx.clone();
        std::thread::spawn(move || {
            let outcome = run_mandrake_blocking(&cmd);
            let _ = tx.send(outcome);
            repaint_ctx.request_repaint();
        });

        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn trigger_folder_browse(&mut self, ctx: &egui::Context, game: Game) {
        if self.picker_rx.is_some() {
            return;
        }
        let prompt = format!(
            "Select your {} data folder (containing tags/):",
            game_label(game)
        );
        let start = self.folders.effective_dir(game).map(Path::to_path_buf);
        let (tx, rx) = mpsc::channel();
        self.picker_rx = Some(rx);
        let repaint_ctx = ctx.clone();
        std::thread::spawn(move || {
            let picked = pick_folder(&prompt, start.as_deref());
            let _ = tx.send((game, picked));
            repaint_ctx.request_repaint();
        });
    }

    fn apply_folder_path(&mut self, game: Game, raw: &str) {
        if game == Game::Myth2 {
            self.interface_plugins_cache = (None, Vec::new());
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            if let Err(e) = self.folders.clear_dir(&self.config_dir, game) {
                self.error_notice = Some(format!("Failed to clear folder: {e}"));
            } else {
                self.sync_folder_input(game);
                self.status_notice = Some(format!(
                    "Cleared configured {} folder",
                    game_short_label(game)
                ));
            }
            return;
        }
        let path = PathBuf::from(trimmed);
        match self.folders.set_dir(&self.config_dir, game, &path) {
            Ok(normalized) => {
                self.sync_folder_input(game);
                self.error_notice = None;
                self.status_notice = Some(format!(
                    "Saved {} folder: {}",
                    game_short_label(game),
                    normalized.display()
                ));
            }
            Err(e) => {
                self.error_notice = Some(format!("Failed to save folder: {e}"));
            }
        }
    }

    fn installed_interface_plugins(&mut self) -> Vec<String> {
        let current_dir = self
            .folders
            .effective_dir(Game::Myth2)
            .map(Path::to_path_buf);
        if self.interface_plugins_cache.0 != current_dir {
            let found = current_dir
                .as_deref()
                .map(mandrake_tag::tag_files::interface_plugins)
                .unwrap_or_default();
            self.interface_plugins_cache = (current_dir, found);
        }
        self.interface_plugins_cache.1.clone()
    }

    fn poll_background_tasks(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.running_rx
            && let Ok(outcome) = rx.try_recv()
        {
            self.running_rx = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            if outcome.success {
                self.status_notice = Some(format!(
                    "{} exited cleanly.",
                    game_short_label(self.state.game)
                ));
                self.launch_error = None;
            } else {
                let summary = if let Some(err) = outcome.spawn_error {
                    err
                } else if let Some(code) = outcome.exit_code {
                    format!("Mandrake exited with non-zero status (exit code {code}).")
                } else {
                    "Mandrake terminated unexpectedly.".to_owned()
                };
                self.launch_error = Some(LaunchErrorBanner {
                    summary,
                    stderr_tail: outcome.stderr_tail,
                });
                self.status_notice = None;
            }
        }

        if let Some(rx) = &self.picker_rx
            && let Ok((game, picked)) = rx.try_recv()
        {
            self.picker_rx = None;
            if let Some(path) = picked {
                let raw = path.to_string_lossy().into_owned();
                self.apply_folder_path(game, &raw);
            }
        }
    }

    fn step_capture_script(&mut self, ctx: &egui::Context) {
        let Some(script) = self.capture.as_mut() else {
            return;
        };

        if let Some(slot) = &script.pending_save {
            let done = slot.lock().ok().and_then(|mut g| g.take());
            if let Some(result) = done {
                script.pending_save = None;
                if let Err(e) = result {
                    eprintln!("capture error: {e}");
                }
                script.tab_index += 1;
                if script.tab_index >= LauncherTab::ALL.len() {
                    self.capture = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                self.active_tab = LauncherTab::ALL[script.tab_index];
                script.settle_frames = 3;
            }
            ctx.request_repaint();
            return;
        }

        let target_tab = LauncherTab::ALL[script.tab_index];
        if self.active_tab != target_tab {
            self.active_tab = target_tab;
            script.settle_frames = 3;
            ctx.request_repaint();
            return;
        }

        if script.settle_frames > 0 {
            script.settle_frames -= 1;
            ctx.request_repaint();
            return;
        }

        let out_path = script.out_dir.join(target_tab.capture_filename());
        let slot: CaptureSlot = Arc::new(Mutex::new(None));
        let slot_cb = Arc::clone(&slot);
        let repaint_ctx = ctx.clone();
        let cb = egui::ScreenshotCallback::new(move |image: Arc<egui::ColorImage>| {
            let width = image.resolution()[0] as u32;
            let height = image.resolution()[1] as u32;
            let mut rgba = Vec::with_capacity(image.pixels().len() * 4);
            for p in image.pixels() {
                rgba.extend_from_slice(&p.to_array());
            }
            let res = write_rgba_png(&out_path, width, height, &rgba);
            if let Ok(mut guard) = slot_cb.lock() {
                *guard = Some(res);
            }
            repaint_ctx.request_repaint();
        });
        script.pending_save = Some(slot);
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(cb));
        ctx.request_repaint();
    }

    fn render_header(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Mandrake Launcher")
                    .size(19.0)
                    .strong()
                    .color(Color32::from_rgb(235, 240, 248)),
            );
            ui.add_space(16.0);
            ui.label(
                RichText::new("Game:")
                    .strong()
                    .color(Color32::from_gray(180)),
            );
            for game in ALL_GAMES {
                let selected = self.state.game == game;
                let valid = self.folders.validation(game).is_valid();
                let label = if valid {
                    game_short_label(game).to_owned()
                } else {
                    format!("{} !", game_short_label(game))
                };
                let resp = ui.selectable_label(selected, label);
                if !valid {
                    resp.clone()
                        .on_hover_text("Data folder not configured or invalid");
                }
                if resp.clicked() && !selected {
                    self.select_game(game);
                }
            }
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Preset:")
                    .strong()
                    .color(Color32::from_gray(180)),
            );
            let current_label = if self.shipped_modified {
                format!("{} (Modified)", self.state.preset.display_name())
            } else if self.state.preset.is_shipped() {
                format!("{} (Shipped)", self.state.preset.display_name())
            } else {
                self.state.preset.display_name()
            };

            let mut chosen: Option<PresetId> = None;
            egui::ComboBox::from_id_salt("preset_selector")
                .width(240.0)
                .selected_text(current_label)
                .show_ui(ui, |ui| {
                    ui.label(
                        RichText::new("Shipped Presets (Read-Only)")
                            .small()
                            .color(Color32::from_gray(150)),
                    );
                    for shipped in ShippedPreset::ALL {
                        let id = PresetId::Shipped(shipped);
                        if ui
                            .selectable_label(self.state.preset == id, shipped.label())
                            .clicked()
                        {
                            chosen = Some(id);
                        }
                    }
                    ui.separator();
                    ui.label(
                        RichText::new("Custom Presets")
                            .small()
                            .color(Color32::from_gray(150)),
                    );
                    if self.store.custom_names().is_empty() {
                        ui.label(
                            RichText::new("  (None yet — click Clone to create one)")
                                .italics()
                                .color(Color32::from_gray(130)),
                        );
                    } else {
                        for name in self.store.custom_names() {
                            let id = PresetId::Custom(name.clone());
                            if ui.selectable_label(self.state.preset == id, name).clicked() {
                                chosen = Some(id);
                            }
                        }
                    }
                });
            if let Some(id) = chosen
                && id != self.state.preset
            {
                self.select_preset(id);
            }

            if ui.button("Clone...").clicked() {
                self.modal = Some(ModalDialog::ClonePreset {
                    name_input: self.store.suggest_clone_name(&self.state.preset),
                    save_pending_edits: self.shipped_modified,
                });
            }

            let is_custom = self.state.preset.custom_name().is_some();
            if ui
                .add_enabled(is_custom, egui::Button::new("Rename..."))
                .clicked()
                && let Some(old_name) = self.state.preset.custom_name().map(str::to_owned)
            {
                self.modal = Some(ModalDialog::RenamePreset {
                    new_name: old_name.clone(),
                    old_name,
                });
            }
            if ui
                .add_enabled(is_custom, egui::Button::new("Delete"))
                .clicked()
                && let Some(name) = self.state.preset.custom_name().map(str::to_owned)
            {
                self.modal = Some(ModalDialog::ConfirmDelete { name });
            }

            let active_default = self.resolved_default_preset(self.state.game);
            if self.state.preset != active_default {
                let tip = format!(
                    "Use `{}` as the default preset for {}",
                    self.state.preset.display_name(),
                    game_short_label(self.state.game)
                );
                if ui.button("Set as Default").on_hover_text(tip).clicked() {
                    let preset = self.state.preset.clone();
                    self.set_game_default_preset(self.state.game, preset);
                }
            }

            if self.shipped_modified {
                ui.add_space(6.0);
                ui.label(
                    RichText::new("(Modified — Save As...)")
                        .strong()
                        .color(Color32::from_rgb(245, 195, 85)),
                );
                if ui.button("Save as Custom Preset...").clicked() {
                    self.modal = Some(ModalDialog::ClonePreset {
                        name_input: self.store.suggest_clone_name(&self.state.preset),
                        save_pending_edits: true,
                    });
                }
                if ui.button("Discard").clicked() {
                    let id = self.state.preset.clone();
                    self.select_preset(id);
                }
            }
        });

        ui.add_space(4.0);
        ui.separator();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.spacing_mut().button_padding = Vec2::new(8.0, 5.0);
            ui.horizontal(|ui| {
                for tab in LauncherTab::ALL {
                    let selected = self.active_tab == tab;
                    let mut label = tab.label().to_owned();
                    if tab == LauncherTab::PerMapOptions && self.per_map_is_dirty() {
                        label.push_str(" *");
                    }
                    if ui
                        .selectable_label(selected, RichText::new(label).size(13.5))
                        .clicked()
                    {
                        if self.active_tab != tab {
                            self.key_capture = None;
                        }
                        self.active_tab = tab;
                    }
                }
            });
        });
        ui.add_space(2.0);
    }

    fn render_banners(&mut self, ui: &mut egui::Ui) {
        if let Some(banner) = self.launch_error.clone() {
            let mut dismiss = false;
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(66, 26, 28))
                .stroke(Stroke::new(1.0, Color32::from_rgb(185, 72, 76)))
                .inner_margin(Margin::same(10))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&banner.summary)
                                .strong()
                                .color(Color32::from_rgb(255, 195, 195)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Dismiss").clicked() {
                                dismiss = true;
                            }
                        });
                    });
                    if !banner.stderr_tail.is_empty() {
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .id_salt("launch_error_stderr")
                            .max_height(110.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&banner.stderr_tail)
                                            .monospace()
                                            .size(12.0)
                                            .color(Color32::from_rgb(245, 220, 220)),
                                    )
                                    .selectable(true),
                                );
                            });
                    }
                });
            if dismiss {
                self.launch_error = None;
            }
            ui.add_space(6.0);
        }

        if let Some(err) = self.error_notice.clone() {
            let mut dismiss = false;
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(60, 32, 24))
                .stroke(Stroke::new(1.0, Color32::from_rgb(190, 100, 60)))
                .inner_margin(Margin::same(8))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(err).color(Color32::from_rgb(255, 210, 185)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Dismiss").clicked() {
                                dismiss = true;
                            }
                        });
                    });
                });
            if dismiss {
                self.error_notice = None;
            }
            ui.add_space(6.0);
        }

        if !self.folders.validation(self.state.game).is_valid()
            && self.active_tab != LauncherTab::GamesAndFolders
        {
            let hint = match self.folders.validation(self.state.game) {
                FolderValidation::Unconfigured => "not configured yet".to_owned(),
                FolderValidation::Invalid { hint } => hint,
                FolderValidation::Valid { .. } => String::new(),
            };
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(56, 46, 22))
                .stroke(Stroke::new(1.0, Color32::from_rgb(190, 155, 65)))
                .inner_margin(Margin::same(8))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} data folder is {hint}.",
                                game_label(self.state.game)
                            ))
                            .color(Color32::from_rgb(250, 225, 145)),
                        );
                        if ui.button("Locate Folder...").clicked() {
                            self.active_tab = LauncherTab::GamesAndFolders;
                        }
                    });
                });
            ui.add_space(6.0);
        }
    }

    fn render_footer(&mut self, ui: &mut egui::Ui) {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let left_width = (ui.available_width() - 185.0).max(160.0);
            ui.allocate_ui_with_layout(
                Vec2::new(left_width, 38.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "{}  |  Preset: {}",
                                game_label(self.state.game),
                                self.state.preset.display_name()
                            ))
                            .strong()
                            .color(Color32::from_gray(215)),
                        )
                        .truncate(),
                    );
                    if let Some(status) = &self.status_notice {
                        ui.add(
                            egui::Label::new(
                                RichText::new(status)
                                    .small()
                                    .color(Color32::from_rgb(145, 210, 165)),
                            )
                            .truncate(),
                        );
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "Config folder: {}",
                                    self.config_dir.display()
                                ))
                                .small()
                                .color(Color32::from_gray(140)),
                            )
                            .truncate(),
                        );
                    }
                },
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let play_check = self.can_play();
                let enabled = play_check.is_ok();
                let btn_label = if self.running_rx.is_some() {
                    "Running...".to_owned()
                } else {
                    format!("Play {}", game_short_label(self.state.game))
                };
                let fill = if enabled {
                    Color32::from_rgb(44, 128, 74)
                } else {
                    Color32::from_rgb(55, 60, 68)
                };
                let btn = egui::Button::new(
                    RichText::new(btn_label)
                        .size(15.0)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(fill)
                .min_size(Vec2::new(165.0, 36.0));

                let response = ui.add_enabled(enabled, btn);
                if let Err(reason) = &play_check {
                    response.clone().on_disabled_hover_text(reason);
                }
                if response.clicked() {
                    let ctx = ui.ctx().clone();
                    self.trigger_play(&ctx);
                }
            });
        });
        ui.add_space(2.0);
    }

    fn section_frame(
        ui: &mut egui::Ui,
        title: &str,
        subtitle: Option<&str>,
        body: impl FnOnce(&mut egui::Ui),
    ) {
        egui::Frame::group(ui.style())
            .fill(Color32::from_rgb(26, 29, 36))
            .stroke(Stroke::new(1.0, Color32::from_rgb(48, 53, 66)))
            .inner_margin(Margin::same(14))
            .corner_radius(CornerRadius::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(title)
                        .size(15.0)
                        .strong()
                        .color(Color32::from_rgb(228, 234, 246)),
                );
                if let Some(sub) = subtitle {
                    ui.label(RichText::new(sub).small().color(Color32::from_gray(155)));
                }
                ui.add_space(8.0);
                body(ui);
            });
    }

    fn render_games_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Click a game card to choose which game to play. Data folders are stored once globally in mandrake.toml ([game]) and shared across all presets.",
            )
            .color(Color32::from_gray(180)),
        );
        ui.add_space(8.0);

        for game in ALL_GAMES {
            let idx = Self::game_index(game);
            let validation = self.folders.validation(game);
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

    fn render_display_tab(&mut self, ui: &mut egui::Ui) {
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
                                &mut self.resolution_scale_pct,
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
                                    let active = self.resolution_scale_pct == pct;
                                    if ui
                                        .selectable_label(active, label)
                                        .on_hover_text(scale_tip)
                                        .clicked()
                                        && !active
                                    {
                                        self.resolution_scale_pct = pct;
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

    fn render_audio_tab(&mut self, ui: &mut egui::Ui) {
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
                                &mut self.sound_audio.sound_3d,
                                "Enable 3D spatial panning and Doppler (Myth II, TFL, Myth III)",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Reverb");
                        ui.add_enabled_ui(self.sound_audio.sound_3d, |ui| {
                            changed |= enum_combo_with_tooltip(
                                ui,
                                "sound_reverb",
                                220.0,
                                &mut self.sound_audio.reverb,
                                &[ReverbPref::Auto, ReverbPref::On, ReverbPref::Off],
                                ReverbPref::label,
                                "Auto enables EAX reverb only for maps with an explicit preset (1..=21), keeping unconfigured outdoor maps dry. On enables full engine EAX reverb. Off disables reverb while keeping 3D panning. Requires 3D Sound.",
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

    fn render_interface_tab(&mut self, ui: &mut egui::Ui) {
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

    fn poll_key_capture(&mut self, ctx: &egui::Context) {
        if self.modal.is_some() {
            self.key_capture = None;
            return;
        }
        let Some(mut capture) = self.key_capture else {
            return;
        };
        let events = ctx.input(|i| i.events.clone());
        let mut finished: Option<Option<KeyBinding>> = None;

        for event in events {
            match event {
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    repeat: false,
                    ..
                } => {
                    finished = Some(None);
                    break;
                }
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                } => {
                    if is_egui_modifier_key(key) {
                        capture.pending_modifier = egui_key_to_myth_key(key, physical_key);
                    } else if let Some(binding) =
                        binding_from_egui_key(key, physical_key, modifiers)
                    {
                        finished = Some(Some(binding));
                        break;
                    }
                }
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed: false,
                    ..
                } => {
                    if is_egui_modifier_key(key)
                        && let Some(released) = egui_key_to_myth_key(key, physical_key)
                        && capture.pending_modifier == Some(released)
                    {
                        finished = Some(Some(KeyBinding {
                            key: released,
                            modifiers: KeyModifiers::default(),
                        }));
                        break;
                    }
                }
                egui::Event::Copy => {
                    if let Some(c) = MythKey::from_name("C") {
                        finished = Some(Some(KeyBinding {
                            key: c,
                            modifiers: KeyModifiers {
                                ctrl: true,
                                shift: false,
                                alt: false,
                            },
                        }));
                        break;
                    }
                }
                egui::Event::Cut => {
                    if let Some(x) = MythKey::from_name("X") {
                        finished = Some(Some(KeyBinding {
                            key: x,
                            modifiers: KeyModifiers {
                                ctrl: true,
                                shift: false,
                                alt: false,
                            },
                        }));
                        break;
                    }
                }
                egui::Event::Paste(_) => {
                    if let Some(v) = MythKey::from_name("V") {
                        finished = Some(Some(KeyBinding {
                            key: v,
                            modifiers: KeyModifiers {
                                ctrl: true,
                                shift: false,
                                alt: false,
                            },
                        }));
                        break;
                    }
                }
                _ => {}
            }
        }

        match finished {
            Some(Some(binding)) => {
                self.key_capture = None;
                self.controls
                    .profile_mut(capture.profile)
                    .set_bindings(capture.action, vec![binding]);
                self.on_controls_edited(capture.profile);
            }
            Some(None) => {
                self.key_capture = None;
            }
            None => {
                self.key_capture = Some(capture);
            }
        }
    }

    fn render_controls_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.poll_key_capture(&ctx);

        let mut changed = false;

        egui::Frame::group(ui.style())
            .fill(Color32::from_rgb(26, 29, 36))
            .stroke(Stroke::new(1.0, Color32::from_rgb(48, 53, 66)))
            .inner_margin(Margin::symmetric(11, 8))
            .corner_radius(CornerRadius::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Profile:")
                            .strong()
                            .color(Color32::from_gray(185)),
                    );
                    for candidate in ControlsProfile::ALL {
                        let selected = self.controls_profile == candidate;
                        let label = format!("{} ({})", candidate.label(), candidate.table_name());
                        if ui.selectable_label(selected, label).clicked() && !selected {
                            self.controls_profile = candidate;
                            self.key_capture = None;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Reset Controls to Defaults").clicked() {
                            self.key_capture = None;
                            self.controls
                                .profile_mut(self.controls_profile)
                                .reset_to_defaults();
                            changed = true;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Layout:")
                            .strong()
                            .color(Color32::from_gray(185)),
                    );
                    let current_preset = self.controls.profile(self.controls_profile).preset;
                    if ui
                        .selectable_label(
                            current_preset == LayoutPreset::RightHanded,
                            "Right Handed (WASD)",
                        )
                        .clicked()
                    {
                        self.key_capture = None;
                        self.controls
                            .profile_mut(self.controls_profile)
                            .apply_layout_preset(LayoutPreset::RightHanded);
                        changed = true;
                    }
                    if ui
                        .selectable_label(
                            current_preset == LayoutPreset::LeftHanded,
                            "Left Handed (Keypad)",
                        )
                        .clicked()
                    {
                        self.key_capture = None;
                        self.controls
                            .profile_mut(self.controls_profile)
                            .apply_layout_preset(LayoutPreset::LeftHanded);
                        changed = true;
                    }
                });
            });

        let active_profile = self.controls_profile;
        let options_table_label = match active_profile {
            ControlsProfile::Myth2 => "Mouse & camera behavior stored in [controls.options].",
            ControlsProfile::Tfl => "Mouse & camera behavior stored in [tfl.controls.options].",
        };
        let bindings_table_label = match active_profile {
            ControlsProfile::Myth2 => {
                "Stored in [controls.bindings]. Click any key button to rebind, or press Esc to cancel."
            }
            ControlsProfile::Tfl => {
                "Stored in [tfl.controls.bindings]. Click any key button to rebind, or press Esc to cancel."
            }
        };

        ui.add_space(8.0);
        Self::section_frame(
            ui,
            "Mouse & Behavior Options",
            Some(options_table_label),
            |ui| {
                let opts = &mut self.controls.profile_mut(active_profile).options;
                egui::Grid::new(("controls_options_dropdowns", active_profile))
                    .num_columns(4)
                    .spacing([14.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Right Click");
                        changed |= enum_combo_width(
                            ui,
                            "ctrl_right_click",
                            185.0,
                            &mut opts.right_click,
                            RightClickOption::ALL,
                            RightClickOption::label,
                        );
                        ui.label("Mouse Wheel");
                        changed |= enum_combo_width(
                            ui,
                            "ctrl_mouse_wheel",
                            185.0,
                            &mut opts.mouse_wheel,
                            MouseWheelOption::ALL,
                            MouseWheelOption::label,
                        );
                        ui.end_row();

                        ui.label("Caps Lock");
                        changed |= enum_combo_width(
                            ui,
                            "ctrl_caps_lock",
                            185.0,
                            &mut opts.caps_lock,
                            CapsLockOption::ALL,
                            CapsLockOption::label,
                        );
                        ui.label("Horiz. Mouse Movement");
                        changed |= enum_combo_width(
                            ui,
                            "ctrl_horiz_mouse",
                            185.0,
                            &mut opts.horiz_mouse_movement,
                            HorizMouseMovementOption::ALL,
                            HorizMouseMovementOption::label,
                        );
                        ui.end_row();
                    });

                ui.add_space(8.0);
                egui::Grid::new(("controls_options_checks", active_profile))
                    .num_columns(3)
                    .spacing([20.0, 4.0])
                    .min_col_width(220.0)
                    .show(ui, |ui| {
                        changed |= ui
                            .checkbox(&mut opts.enable_mouse_movement, "Edge scrolling")
                            .on_hover_text("enable_mouse_movement")
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut opts.left_click_doesnt_gesture,
                                "Left click doesn't gesture",
                            )
                            .on_hover_text("left_click_doesnt_gesture")
                            .changed();
                        changed |= ui
                            .checkbox(&mut opts.right_click_through_ui, "Right click through UI")
                            .on_hover_text("right_click_through_ui")
                            .changed();
                        ui.end_row();

                        changed |= ui
                            .checkbox(
                                &mut opts.top_corners_rotate_camera,
                                "Top corners rotate camera",
                            )
                            .on_hover_text("top_corners_rotate_camera")
                            .changed();
                        changed |= ui
                            .checkbox(&mut opts.tfl_mouse_actions, "TFL mouse actions")
                            .on_hover_text("tfl_mouse_actions")
                            .changed();
                        changed |= ui
                            .checkbox(&mut opts.tilde_ignores_inventory, "Tilde ignores inventory")
                            .on_hover_text("tilde_ignores_inventory")
                            .changed();
                        ui.end_row();

                        changed |= ui
                            .checkbox(
                                &mut opts.bottom_corners_orbit_camera,
                                "Bottom corners orbit camera",
                            )
                            .on_hover_text("bottom_corners_orbit_camera")
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut opts.use_control_bar_inventory,
                                "Use control bar inventory",
                            )
                            .on_hover_text("use_control_bar_inventory")
                            .changed();
                        changed |= ui
                            .checkbox(&mut opts.system_keyboard_layout, "System keyboard layout")
                            .on_hover_text("system_keyboard_layout")
                            .changed();
                        ui.end_row();

                        changed |= ui
                            .checkbox(&mut opts.reverse_axis, "Reverse horizontal axis")
                            .on_hover_text("reverse_axis")
                            .changed();
                        changed |= ui
                            .checkbox(&mut opts.alternate_preset_recall, "Alternate preset recall")
                            .on_hover_text("alternate_preset_recall")
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut opts.alternate_unit_selection,
                                "Alternate unit selection",
                            )
                            .on_hover_text("alternate_unit_selection")
                            .changed();
                        ui.end_row();
                    });
            },
        );

        ui.add_space(8.0);
        let duplicates = self.controls.profile(active_profile).duplicate_bindings();
        let mut start_capture: Option<ControlAction> = None;
        let mut cancel_capture = false;
        let mut unbind_action: Option<ControlAction> = None;
        let mut reset_action: Option<ControlAction> = None;

        Self::section_frame(ui, "Key Bindings", Some(bindings_table_label), |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Filter:").color(Color32::from_gray(180)));
                let filter_width = (ui.available_width() - 75.0).max(160.0);
                let search_resp = ui.add_sized(
                    Vec2::new(filter_width, 26.0),
                    egui::TextEdit::singleline(&mut self.controls_search)
                        .hint_text("Search actions or keys (e.g. zoom, preset, F7, Ctrl+Q)..."),
                );
                if search_resp.gained_focus() {
                    cancel_capture = true;
                }
                if ui
                    .add_enabled(!self.controls_search.is_empty(), egui::Button::new("Clear"))
                    .clicked()
                {
                    self.controls_search.clear();
                }
            });

            if !duplicates.is_empty() {
                ui.add_space(8.0);
                egui::Frame::group(ui.style())
                    .fill(Color32::from_rgb(56, 45, 22))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(195, 155, 65)))
                    .inner_margin(Margin::same(8))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let summary = duplicates
                            .iter()
                            .map(|(binding, actions)| {
                                let names = actions
                                    .iter()
                                    .map(|a| a.label())
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                format!("{binding} ({names})")
                            })
                            .collect::<Vec<_>>()
                            .join("  |  ");
                        ui.label(
                            RichText::new(format!("Duplicate bindings: {summary}"))
                                .small()
                                .color(Color32::from_rgb(252, 224, 142)),
                        );
                    });
            }

            let query = self.controls_search.trim().to_ascii_lowercase();
            let cfg = self.controls.profile(active_profile);
            let mut matched_any = false;

            for group in ActionGroup::ALL {
                let actions: Vec<ControlAction> = ControlAction::ALL
                    .iter()
                    .copied()
                    .filter(|&a| a.group() == group)
                    .filter(|&a| {
                        if query.is_empty() {
                            return true;
                        }
                        let binding_text =
                            format_binding_list(cfg.bindings(a)).to_ascii_lowercase();
                        a.label().to_ascii_lowercase().contains(&query)
                            || a.config_name().contains(&query)
                            || group.label().to_ascii_lowercase().contains(&query)
                            || binding_text.contains(&query)
                    })
                    .collect();

                if actions.is_empty() {
                    continue;
                }
                matched_any = true;
                ui.add_space(10.0);
                ui.label(
                    RichText::new(group.label())
                        .size(13.5)
                        .strong()
                        .color(Color32::from_rgb(148, 192, 248)),
                );
                ui.separator();

                egui::Grid::new(("controls_group_grid", active_profile, group as u8))
                    .num_columns(4)
                    .spacing([12.0, 5.0])
                    .striped(true)
                    .show(ui, |ui| {
                        for action in actions {
                            let bindings = cfg.bindings(action);
                            let is_capturing = self
                                .key_capture
                                .is_some_and(|c| c.profile == active_profile && c.action == action);
                            let conflicts = cfg.conflicts_for(action);
                            let is_default = cfg.is_action_default(action);

                            ui.add_sized(
                                Vec2::new(230.0, 24.0),
                                egui::Label::new(
                                    RichText::new(action.label())
                                        .color(Color32::from_rgb(228, 234, 244)),
                                )
                                .halign(egui::Align::LEFT),
                            )
                            .on_hover_text(action.config_name());

                            let btn_text = if is_capturing {
                                RichText::new("Press a key... (Esc cancel)")
                                    .strong()
                                    .color(Color32::WHITE)
                            } else if bindings.is_empty() {
                                RichText::new("(Unbound)")
                                    .italics()
                                    .color(Color32::from_gray(135))
                            } else {
                                RichText::new(format_binding_list(bindings))
                                    .monospace()
                                    .color(Color32::from_rgb(235, 242, 252))
                            };

                            let mut btn =
                                egui::Button::new(btn_text).min_size(Vec2::new(210.0, 25.0));
                            if is_capturing {
                                btn = btn
                                    .fill(Color32::from_rgb(48, 102, 178))
                                    .stroke(Stroke::new(1.5, Color32::from_rgb(130, 188, 255)));
                            } else if !conflicts.is_empty() {
                                btn = btn.stroke(Stroke::new(1.0, Color32::from_rgb(215, 168, 65)));
                            }

                            if ui.add(btn).clicked() {
                                if is_capturing {
                                    cancel_capture = true;
                                } else {
                                    start_capture = Some(action);
                                }
                            }

                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(!bindings.is_empty(), egui::Button::new("Unbind"))
                                    .clicked()
                                {
                                    unbind_action = Some(action);
                                }
                                if ui
                                    .add_enabled(!is_default, egui::Button::new("Reset"))
                                    .clicked()
                                {
                                    reset_action = Some(action);
                                }
                            });

                            if !conflicts.is_empty() {
                                let detail = conflicts
                                    .iter()
                                    .map(|(k, others)| {
                                        let list = others
                                            .iter()
                                            .map(|a| a.label())
                                            .collect::<Vec<_>>()
                                            .join(", ");
                                        format!("{k} is also bound to: {list}")
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(78, 58, 22))
                                    .stroke(Stroke::new(1.0, Color32::from_rgb(215, 168, 65)))
                                    .inner_margin(Margin::symmetric(6, 2))
                                    .corner_radius(CornerRadius::same(8))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("Duplicate")
                                                .small()
                                                .strong()
                                                .color(Color32::from_rgb(252, 220, 130)),
                                        )
                                        .on_hover_text(detail);
                                    });
                            } else {
                                ui.label("");
                            }

                            ui.end_row();
                        }
                    });
            }

            if !matched_any {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("No bindings match your search filter.")
                        .italics()
                        .color(Color32::from_gray(150)),
                );
            }
        });

        if cancel_capture {
            self.key_capture = None;
        }
        if let Some(action) = start_capture {
            self.key_capture = Some(KeyCaptureState {
                profile: active_profile,
                action,
                pending_modifier: None,
            });
            ui.ctx().memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        if let Some(action) = unbind_action {
            self.key_capture = None;
            self.controls.profile_mut(active_profile).unbind(action);
            changed = true;
        }
        if let Some(action) = reset_action {
            self.key_capture = None;
            self.controls
                .profile_mut(active_profile)
                .reset_action(action);
            changed = true;
        }

        if changed {
            self.on_controls_edited(active_profile);
        }
    }

    fn render_per_map_tab(&mut self, ui: &mut egui::Ui) {
        let is_shipped = self.state.preset.is_shipped();

        ui.label(
            RichText::new(
                "Edit only this preset's [fog], [lighting], and [water] tables (including [fog.map.*], [fog.tfl.map.*], [lighting.map.*], [lighting.tfl.map.*], and [water.map.*]). Other tables are left untouched.",
            )
            .color(Color32::from_gray(180)),
        );
        ui.add_space(8.0);

        if is_shipped {
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(35, 42, 56))
                .stroke(Stroke::new(1.0, Color32::from_rgb(80, 120, 180)))
                .inner_margin(Margin::same(10))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(
                                "Shipped presets are read-only. Clone into a custom preset to edit per-map TOML overrides.",
                            )
                            .color(Color32::from_rgb(200, 220, 250)),
                        );
                        if ui.button("Clone to Custom Preset...").clicked() {
                            self.modal = Some(ModalDialog::ClonePreset {
                                name_input: self.store.suggest_clone_name(&self.state.preset),
                                save_pending_edits: self.shipped_modified,
                            });
                        }
                    });
                });
            ui.add_space(8.0);
        }

        let game_dir = self
            .folders
            .effective_dir(self.per_map_game.game())
            .map(Path::to_path_buf);
        let maps: Vec<MapEntry> = self
            .map_catalog
            .maps(self.per_map_game, game_dir.as_deref())
            .to_vec();
        let selected_map = self
            .per_map_selected_id
            .as_deref()
            .and_then(|id| maps.iter().find(|m| m.mesh_id == id))
            .or_else(|| maps.first())
            .cloned();
        if let Some(m) = &selected_map
            && self.per_map_selected_id.as_deref() != Some(m.mesh_id.as_str())
        {
            self.per_map_selected_id = Some(m.mesh_id.clone());
        }

        egui::Frame::group(ui.style())
            .fill(Color32::from_rgb(26, 29, 36))
            .stroke(Stroke::new(1.0, Color32::from_rgb(48, 53, 66)))
            .inner_margin(Margin::symmetric(11, 8))
            .corner_radius(CornerRadius::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Add Map Block:")
                            .strong()
                            .color(Color32::from_rgb(225, 232, 245)),
                    );

                    for candidate in PerMapGame::ALL {
                        let active = self.per_map_game == candidate;
                        if ui.selectable_label(active, candidate.label()).clicked() && !active {
                            self.per_map_game = candidate;
                            self.per_map_selected_id = None;
                            self.per_map_search.clear();
                            self.per_map_add_notice = None;
                        }
                    }

                    ui.separator();
                    ui.label(RichText::new("Map:").color(Color32::from_gray(180)));
                    let map_label = selected_map
                        .as_ref()
                        .map_or_else(|| "(No maps)".to_owned(), MapEntry::display_label);
                    let mut newly_selected: Option<String> = None;
                    egui::ComboBox::from_id_salt("per_map_picker_combo")
                        .width(270.0)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .selected_text(map_label)
                        .show_ui(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    Vec2::new(205.0, 24.0),
                                    egui::TextEdit::singleline(&mut self.per_map_search)
                                        .hint_text("Search name or ID..."),
                                );
                                if ui
                                    .add_enabled(
                                        !self.per_map_search.is_empty(),
                                        egui::Button::new("Clear"),
                                    )
                                    .clicked()
                                {
                                    self.per_map_search.clear();
                                }
                            });
                            ui.separator();
                            let query = self.per_map_search.trim().to_ascii_lowercase();
                            egui::ScrollArea::vertical()
                                .id_salt("per_map_picker_list")
                                .max_height(240.0)
                                .show(ui, |ui| {
                                    let mut any = false;
                                    for entry in &maps {
                                        let label = entry.display_label();
                                        if !query.is_empty()
                                            && !label.to_ascii_lowercase().contains(&query)
                                            && !entry.mesh_id.to_ascii_lowercase().contains(&query)
                                        {
                                            continue;
                                        }
                                        any = true;
                                        let is_cur = self.per_map_selected_id.as_deref()
                                            == Some(entry.mesh_id.as_str());
                                        if ui.selectable_label(is_cur, &label).clicked() {
                                            newly_selected = Some(entry.mesh_id.clone());
                                            ui.close();
                                        }
                                    }
                                    if !any {
                                        ui.label(
                                            RichText::new("No maps match filter.")
                                                .italics()
                                                .color(Color32::from_gray(145)),
                                        );
                                    }
                                });
                        });
                    if let Some(id) = newly_selected {
                        self.per_map_selected_id = Some(id);
                        self.per_map_add_notice = None;
                    }

                    ui.label(RichText::new("Type:").color(Color32::from_gray(180)));
                    if enum_combo_width(
                        ui,
                        "per_map_block_kind",
                        96.0,
                        &mut self.per_map_block_kind,
                        &PerMapBlockKind::ALL,
                        PerMapBlockKind::label,
                    ) {
                        self.per_map_add_notice = None;
                    }

                    let can_add = !is_shipped && selected_map.is_some();
                    let add_resp = ui
                        .add_enabled(can_add, egui::Button::new("Add Block"))
                        .on_disabled_hover_text(
                            "Clone this shipped preset into a custom preset to add per-map blocks.",
                        );
                    if add_resp.clicked()
                        && let Some(entry) = selected_map.as_ref()
                    {
                        match append_map_block(
                            &self.per_map_text,
                            self.per_map_game,
                            self.per_map_block_kind,
                            entry,
                        ) {
                            AppendBlockResult::Appended(next) => {
                                self.per_map_text = next;
                                self.per_map_validation = validate_per_map_toml(&self.per_map_text);
                                self.per_map_add_notice = Some((
                                    false,
                                    format!(
                                        "Added {} block for {}. Click Save Per-Map Options to persist.",
                                        self.per_map_block_kind.label(),
                                        entry.display_label()
                                    ),
                                ));
                            }
                            AppendBlockResult::Duplicate { header } => {
                                self.per_map_add_notice = Some((
                                    true,
                                    format!(
                                        "{header} already exists in this preset — edit the existing table below."
                                    ),
                                ));
                            }
                        }
                    }
                });

                if let Some((is_warning, msg)) = &self.per_map_add_notice {
                    ui.add_space(4.0);
                    let color = if *is_warning {
                        Color32::from_rgb(245, 195, 85)
                    } else {
                        Color32::from_rgb(145, 210, 165)
                    };
                    ui.label(RichText::new(msg).small().color(color));
                }
            });
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            if ui.button("View Shipped Defaults...").clicked() {
                self.modal = Some(ModalDialog::ShippedPerMapDefaults);
            }
            if !is_shipped {
                if ui.button("Insert Shipped Defaults").clicked() {
                    if self.per_map_text.trim().is_empty() {
                        self.per_map_text = self.shipped_per_map_reference.clone();
                    } else {
                        self.per_map_text.push_str("\n\n");
                        self.per_map_text.push_str(&self.shipped_per_map_reference);
                    }
                    self.per_map_validation = validate_per_map_toml(&self.per_map_text);
                }

                let dirty = self.per_map_is_dirty();
                let valid = self.per_map_validation.is_ok();
                if ui
                    .add_enabled(dirty && valid, egui::Button::new("Save Per-Map Options"))
                    .clicked()
                {
                    self.save_per_map_edits();
                }
                if ui.add_enabled(dirty, egui::Button::new("Revert")).clicked() {
                    self.per_map_text = self.saved_per_map_text.clone();
                    self.per_map_validation = validate_per_map_toml(&self.per_map_text);
                }

                ui.add_space(8.0);
                match &self.per_map_validation {
                    Ok(()) => {
                        let status = if dirty {
                            "Valid TOML (unsaved changes)"
                        } else {
                            "Valid TOML"
                        };
                        ui.label(
                            RichText::new(status)
                                .strong()
                                .color(Color32::from_rgb(115, 215, 145)),
                        );
                    }
                    Err(_) => {
                        ui.label(
                            RichText::new("Invalid TOML — cannot save")
                                .strong()
                                .color(Color32::from_rgb(245, 115, 115)),
                        );
                    }
                }
            }
        });

        if let Err(err) = &self.per_map_validation {
            ui.add_space(6.0);
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(66, 26, 28))
                .stroke(Stroke::new(1.0, Color32::from_rgb(185, 72, 76)))
                .inner_margin(Margin::same(8))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(err.to_string())
                            .monospace()
                            .color(Color32::from_rgb(255, 190, 190)),
                    );
                });
        }

        ui.add_space(8.0);
        let editor_height = (ui.available_height() - 12.0).max(240.0);
        egui::ScrollArea::vertical()
            .id_salt("per_map_editor_scroll")
            .max_height(editor_height)
            .show(ui, |ui| {
                let mut text = self.per_map_text.clone();
                let resp = ui.add_sized(
                    Vec2::new(ui.available_width(), editor_height),
                    egui::TextEdit::multiline(&mut text)
                        .font(egui::TextStyle::Monospace)
                        .code_editor()
                        .interactive(!is_shipped)
                        .hint_text(
                            "# Optional per-map overrides, e.g.:\n# [fog.map.cr01]\n# opacity = 0.3",
                        ),
                );
                if !is_shipped && resp.changed() {
                    self.per_map_text = text;
                    self.per_map_validation = validate_per_map_toml(&self.per_map_text);
                    self.per_map_add_notice = None;
                }
            });
    }

    fn render_advanced_tab(&mut self, ui: &mut egui::Ui) {
        let preview = self.launch_preview_result();
        Self::section_frame(
            ui,
            "Launch Command Preview",
            Some("Exact command and flags executed when you click Play."),
            |ui| match &preview {
                Ok(cmd) => {
                    let mut readonly = cmd.clone();
                    ui.add_sized(
                        Vec2::new(ui.available_width(), 56.0),
                        egui::TextEdit::multiline(&mut readonly)
                            .font(egui::TextStyle::Monospace)
                            .interactive(false),
                    );
                    ui.add_space(6.0);
                    if ui.button("Copy Command").clicked() {
                        ui.ctx().copy_text(cmd.clone());
                        self.status_notice = Some("Copied launch command to clipboard.".to_owned());
                    }
                }
                Err(err) => {
                    ui.label(
                        RichText::new(format!("Cannot assemble command: {err}"))
                            .color(Color32::from_rgb(245, 115, 115)),
                    );
                }
            },
        );

        ui.add_space(12.0);
        Self::section_frame(
            ui,
            "Extra CLI Arguments",
            Some(
                "Optional power-user or troubleshooting flags stored in launcher.toml and appended on Play.",
            ),
            |ui| {
                let resp = ui.add_sized(
                    Vec2::new(ui.available_width(), 28.0),
                    egui::TextEdit::singleline(&mut self.state.extra_args)
                        .font(egui::TextStyle::Monospace)
                        .hint_text("e.g. --plugin \"Patch 1.8.5 Maps\" --mesh 84fd"),
                );
                if resp.changed() {
                    self.save_launcher_state();
                }
                if let Err(err) = split_extra_args(&self.state.extra_args) {
                    ui.label(
                        RichText::new(err)
                            .small()
                            .color(Color32::from_rgb(245, 115, 115)),
                    );
                }
            },
        );

        ui.add_space(12.0);
        Self::section_frame(
            ui,
            "Files & Maintenance",
            Some("Inspect or edit TOML files directly in your OS file manager or text editor."),
            |ui| {
                let active_path = self.store.preview_conf_path(&self.state.preset);
                ui.label(
                    RichText::new(format!("Config folder: {}", self.config_dir.display()))
                        .monospace()
                        .small()
                        .color(Color32::from_gray(190)),
                );
                ui.label(
                    RichText::new(format!("Active preset file: {}", active_path.display()))
                        .monospace()
                        .small()
                        .color(Color32::from_gray(190)),
                );
                ui.label(
                    RichText::new(format!("Mandrake binary: {}", self.mandrake_bin.display()))
                        .monospace()
                        .small()
                        .color(Color32::from_gray(190)),
                );
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Open Config Folder").clicked() {
                        if let Err(e) = std::fs::create_dir_all(&self.config_dir) {
                            self.error_notice = Some(format!("Cannot create config folder: {e}"));
                        } else if let Err(e) = open_in_os(&self.config_dir) {
                            self.error_notice = Some(e);
                        }
                    }
                    if ui.button("Open Active Preset TOML").clicked() {
                        match self.store.materialize_for_launch(&self.state.preset) {
                            Ok(path) => {
                                if let Err(e) = open_in_os(&path) {
                                    self.error_notice = Some(e);
                                }
                            }
                            Err(e) => {
                                self.error_notice = Some(e);
                            }
                        }
                    }
                    if ui.button("Refresh Presets").clicked() {
                        self.store.refresh();
                        self.folders = GlobalGameFolders::load(&self.config_dir);
                        self.map_catalog.clear();
                        for g in ALL_GAMES {
                            self.sync_folder_input(g);
                        }
                        if !self.store.exists(&self.state.preset) {
                            self.select_preset(PresetId::default());
                        } else if !self.shipped_modified {
                            let id = self.state.preset.clone();
                            self.select_preset(id);
                        }
                        self.status_notice = Some("Refreshed presets and folders.".to_owned());
                    }
                });
            },
        );
    }

    fn render_modals(&mut self, ctx: &egui::Context) {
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
                    let override_scale = save_pending_edits.then_some(self.resolution_scale_pct);
                    let override_audio = save_pending_edits.then_some(self.sound_audio);
                    let override_controls = save_pending_edits.then_some(&self.controls);
                    let override_per_map = (self.state.preset.custom_name().is_some()
                        && self.per_map_is_dirty()
                        && self.per_map_validation.is_ok())
                    .then_some(self.per_map_text.as_str());
                    match self.store.clone_preset_with_extras(
                        &self.state.preset,
                        &name_input,
                        override_prefs,
                        override_scale,
                        override_audio,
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

impl eframe::App for LauncherApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background_tasks(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_background_tasks(&ctx);

        egui::Panel::top("launcher_header")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(24, 27, 34))
                    .inner_margin(Margin::symmetric(16, 10))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(42, 47, 58))),
            )
            .show(ui, |ui| {
                self.render_header(ui);
            });

        egui::Panel::bottom("launcher_footer")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(24, 27, 34))
                    .inner_margin(Margin::symmetric(16, 10))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(42, 47, 58))),
            )
            .show(ui, |ui| {
                self.render_footer(ui);
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(20, 22, 27))
                    .inner_margin(Margin::same(16)),
            )
            .show(ui, |ui| {
                self.render_banners(ui);
                egui::ScrollArea::vertical()
                    .id_salt(("tab_scroll", self.active_tab as u8))
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.active_tab {
                        LauncherTab::GamesAndFolders => self.render_games_tab(ui),
                        LauncherTab::Display => self.render_display_tab(ui),
                        LauncherTab::Audio => self.render_audio_tab(ui),
                        LauncherTab::Interface => self.render_interface_tab(ui),
                        LauncherTab::Controls => self.render_controls_tab(ui),
                        LauncherTab::PerMapOptions => self.render_per_map_tab(ui),
                        LauncherTab::Advanced => self.render_advanced_tab(ui),
                    });
            });

        self.render_modals(&ctx);
        self.step_capture_script(&ctx);
    }
}

fn enhanced_water_label(pref: EnhancedWaterPref) -> &'static str {
    match pref {
        EnhancedWaterPref::Off => "Off",
        EnhancedWaterPref::DemoMaps => "Configured Maps Only",
        EnhancedWaterPref::AllMaps => "All Maps",
    }
}

fn enum_combo<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    id: &str,
    current: &mut T,
    variants: &[T],
    label_fn: fn(T) -> &'static str,
) -> bool {
    enum_combo_width(ui, id, 200.0, current, variants, label_fn)
}

fn enum_combo_width<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    id: &str,
    width: f32,
    current: &mut T,
    variants: &[T],
    label_fn: fn(T) -> &'static str,
) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(label_fn(*current))
        .show_ui(ui, |ui| {
            for &variant in variants {
                if ui
                    .selectable_value(current, variant, label_fn(variant))
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

fn enum_combo_with_tooltip<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    id: &str,
    width: f32,
    current: &mut T,
    variants: &[T],
    label_fn: fn(T) -> &'static str,
    tooltip: &str,
) -> bool {
    let mut changed = false;
    let resp = egui::ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(label_fn(*current))
        .show_ui(ui, |ui| {
            for &variant in variants {
                if ui
                    .selectable_value(current, variant, label_fn(variant))
                    .changed()
                {
                    changed = true;
                }
            }
        });
    resp.response.on_hover_text(tooltip);
    changed
}

pub fn menu_art_options(installed_plugins: &[String], current: &MenuArtPref) -> Vec<MenuArtPref> {
    let mut out = vec![MenuArtPref::Art800x600, MenuArtPref::Stock];
    for name in installed_plugins {
        if name.eq_ignore_ascii_case(mandrake_tag::tag_files::INTERFACE_800X600) {
            continue;
        }
        out.push(MenuArtPref::Plugin(name.clone()));
    }
    if matches!(current, MenuArtPref::Plugin(_)) && !out.contains(current) {
        out.push(current.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_art_options_deduplicates_800x600_and_preserves_missing_selection() {
        let installed = vec![
            "Expansive Interface 1024x768".to_owned(),
            mandrake_tag::tag_files::INTERFACE_800X600.to_owned(),
            "Zeta HUD".to_owned(),
        ];

        let opts = menu_art_options(&installed, &MenuArtPref::Art800x600);
        assert_eq!(
            opts,
            vec![
                MenuArtPref::Art800x600,
                MenuArtPref::Stock,
                MenuArtPref::Plugin("Expansive Interface 1024x768".to_owned()),
                MenuArtPref::Plugin("Zeta HUD".to_owned()),
            ]
        );

        let missing = MenuArtPref::Plugin("Uninstalled Interface".to_owned());
        let opts = menu_art_options(&installed, &missing);
        assert_eq!(opts.last(), Some(&missing));
    }
}
