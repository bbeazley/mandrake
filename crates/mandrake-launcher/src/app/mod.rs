mod advanced_tabs;
mod chrome;
mod controls_tab;
mod modals;
mod state;
mod tabs;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use egui::{Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use mandrake_conf::{
    CutsceneFilterPref, EnhancedWaterPref, FirePref, FogPref, FpsCapPref, HdrPref, MenuArtPref,
    PreferencesState, RESOLUTION_SCALE_MAX, RESOLUTION_SCALE_MIN, ReverbPref, SamplingPref,
    SpriteFilterPref, TflSelectionPref, TflSoundRulesPref, TflStatusBarPref, UiFilterPref,
    UiScalePref,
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
