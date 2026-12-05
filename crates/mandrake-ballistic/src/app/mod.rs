mod chrome;
mod editors;
mod mesh_modals;
mod modals;
mod project_ops;
#[cfg(test)]
mod tests;
mod workspace;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use egui::{
    Color32, ColorImage, CornerRadius, Key, KeyboardShortcut, Margin, Modifiers, Pos2, Rect,
    RichText, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use mandrake_common::FourCC;
use mandrake_tag::m3::{m3_entry_tag_display_name, make_m3_entry_tag};

use crate::catalog::{OriginFilter, TagCatalog, TagKey, TagOrigin};
use crate::data_dir::{
    DataDirValidation, discover_myth3_dir, normalize_myth3_dir, validate_myth3_dir,
};
use crate::defaults::{
    MVP_CREATABLE_GROUPS, TagInspection, group_display_name, inspect_tag, validate_fourcc_input,
};
use crate::importers::{
    ColormapImportOptions, DisplacementImportOptions, DisplacementTarget, MediaHeightMode,
    MediaImportOptions, apply_colormap_import_to_project, cmd_import_displacement,
    cmd_import_media_map, cmd_import_terrain_type_map, expected_colormap_dimensions,
    load_image_from_path, load_luma_from_path, save_luma_png, save_rgb_png, save_rgba_png,
};
use crate::launch::{
    LaunchOutcome, TestLaunchSpec, build_test_command, prepare_plugin_for_launch,
    resolve_mandrake_binary, run_mandrake_blocking,
};
use crate::mesh_edit::{
    AxisMode, HeightLockMode, MARKER_FLAG_DETONATES_IMMEDIATELY, MARKER_FLAG_INVISIBLE,
    MARKER_FLAG_INVISIBLE_OBSERVER, MARKER_FLAG_NETGAME_TARGET, MARKER_FLAG_STONE, MESH_MAX_PIXELS,
    MESH_MIN_PIXELS, MarkerEditPatch, NETGAME_TYPE_NAMES, NewMeshSpec, PALETTE_FLAG_AMBIENT_LIFE,
    PALETTE_FLAG_HUNTED_CREATURE, PALETTE_FLAG_MAY_BE_TRADED, PALETTE_FLAG_MAY_USE_VETERANS,
    PALETTE_FLAG_MUST_USE_VETERANS, PALETTE_FLAG_UNCONTROLLABLE, PALETTE_TYPE_OPTIONS,
    angle_to_degrees, cmd_add_palette, cmd_batch_edit_markers, cmd_edit_palette,
    create_new_mesh_in_project, make_palette_entry, palette_extra_flags, palette_type_label,
    palette_type_tag_group, snap_mesh_pixels,
};
use crate::mesh_editor::{ActiveViewportDrag, MeshBottomDrawer, MeshEditorSession, MeshUiAction};
use crate::mesh_header_editor::{
    MeshHeaderModalAction, MeshHeaderModalState, render_mesh_header_window, render_tag_picker,
};
use crate::os_dialog::{pick_folder, pick_open_file, pick_open_image_file, pick_save_file};
use crate::overlays::MarkerDisplayMode;
use crate::project::{DependencyCollectSummary, PluginProject};
use crate::tag_editors::{TagEditorAction, TagEditorSession};
use crate::txst_editor::{
    TxstUiAction, run_collapse_terrain_detail, txst_encode_from_image, txst_merge_rgb_and_alpha,
    txst_split_rgba,
};
use crate::undo::MeshSyncScope;
use crate::viewport::MeshViewport;

#[derive(Clone)]
struct OpenTab {
    key: TagKey,
    name: String,
    origin: TagOrigin,
    byte_len: usize,
    version: i16,
    inspection: TagInspection,
    textures: Vec<(String, TextureHandle)>,
}

#[derive(Clone, Debug)]
enum PendingAction {
    NewPlugin,
    OpenPlugin,
    BuildFromLocal,
    RevertPlugin,
    Quit,
}

#[derive(Clone, Debug)]
struct EditableEntryRow {
    tag_id: String,
    team_count: i32,
    internal_name: String,
    display_name: String,
}

#[derive(Clone, Debug)]
enum ModalDialog {
    CreateTag {
        group_index: usize,
        id_input: String,
        name_input: String,
        error: Option<String>,
    },
    NewMesh {
        id_input: String,
        name_input: String,
        pixel_width: u32,
        pixel_height: u32,
        error: Option<String>,
    },
    EditMarker {
        mesh_key: TagKey,
        selected: Vec<usize>,
        single: bool,
        x_world: f32,
        y_world: f32,
        z_world: f32,
        elevation_world: f32,
        ground_y: f32,
        lock_mode: HeightLockMode,
        apply_z: bool,
        apply_elev: bool,
        yaw_deg: f32,
        apply_yaw: bool,
        pitch_deg: f32,
        apply_pitch: bool,
        roll_deg: f32,
        apply_roll: bool,
        difficulty: i16,
        apply_difficulty: bool,
        flags: [Option<bool>; 5],
    },
    EditMarkerPalette {
        mesh_key: TagKey,
        edit_index: Option<usize>,
        marker_type: i16,
        tag_id_input: String,
        tag_filter: String,
        team_index: i16,
        flags: i16,
        extra_flags: u32,
        error: Option<String>,
    },
    DuplicateTag {
        source: TagKey,
        source_name: String,
        id_input: String,
        name_input: String,
        error: Option<String>,
    },
    TagInfo {
        original: TagKey,
        id_input: String,
        name_input: String,
        error: Option<String>,
    },
    PluginProperties {
        name_input: String,
        url_input: String,
        entries: Vec<EditableEntryRow>,
        error: Option<String>,
    },
    FindDuplicates,
    DependencySummary(DependencyCollectSummary),
    UnsavedChanges {
        pending: PendingAction,
    },
    MeshHeader(Box<MeshHeaderModalState>),
    ImportColormap {
        mesh_key: TagKey,
        path: Option<PathBuf>,
        quality: u8,
        allow_resize: bool,
        error: Option<String>,
    },
    ImportDisplacement {
        mesh_key: TagKey,
        path: Option<PathBuf>,
        min_height_wu: f32,
        max_height_wu: f32,
        target_render: bool,
        target_physics: bool,
        modify_markers: bool,
        error: Option<String>,
    },
    ImportTerrainType {
        mesh_key: TagKey,
        path: Option<PathBuf>,
        error: Option<String>,
    },
    ImportMediaMap {
        mesh_key: TagKey,
        path: Option<PathBuf>,
        threshold: u8,
        constant_mode: bool,
        constant_height_wu: f32,
        min_height_wu: f32,
        max_height_wu: f32,
        clear_below: bool,
        error: Option<String>,
    },
    CollapseTerrainDetail {
        terrain_id: Option<FourCC>,
        detail_id: Option<FourCC>,
        output_id: String,
        output_name: String,
        quality: u8,
        error: Option<String>,
    },
    MergeTxstRgbAlpha {
        txst_key: TagKey,
        stack_idx: usize,
        layer_idx: usize,
        rgb_path: Option<PathBuf>,
        alpha_path: Option<PathBuf>,
        use_jpeg: bool,
        quality: u8,
        error: Option<String>,
    },
    About,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageModalPickTarget {
    Colormap,
    Displacement,
    TerrainType,
    MediaMap,
    MergeRgb,
    MergeAlpha,
}

enum PickerRequest {
    Myth3Folder(Option<PathBuf>),
    OpenPlugin(Option<PathBuf>),
    SavePlugin {
        path: Option<PathBuf>,
        after: Option<PendingAction>,
    },
    ImportMapActions {
        mesh_key: TagKey,
        path: Option<PathBuf>,
    },
    ExportMapActions {
        mesh_key: TagKey,
        path: Option<PathBuf>,
    },
    ModalImage {
        target: ImageModalPickTarget,
        path: Option<PathBuf>,
    },
    TxstImportLayer {
        txst_key: TagKey,
        stack_idx: usize,
        layer_idx: usize,
        path: Option<PathBuf>,
    },
    TxstExportLayer {
        txst_key: TagKey,
        stack_idx: usize,
        layer_idx: usize,
        path: Option<PathBuf>,
    },
    TxstSplitRgba {
        txst_key: TagKey,
        stack_idx: usize,
        layer_idx: usize,
        rgb_path: Option<PathBuf>,
    },
    GrspPickMask {
        grsp_key: TagKey,
        slot_idx: usize,
        path: Option<PathBuf>,
    },
}

struct RunningMandrake {
    rx: Receiver<LaunchOutcome>,
    command_display: String,
    temp_plugin: Option<PathBuf>,
}

struct CachedCatalogGroup {
    group: FourCC,
    items: Vec<(TagKey, String, TagOrigin)>,
}

struct CatalogGroupCache {
    catalog_generation: u64,
    search_query: String,
    origin_filter: OriginFilter,
    groups: Vec<CachedCatalogGroup>,
}

pub struct BallisticApp {
    game_dir: Option<PathBuf>,
    validation: DataDirValidation,
    catalog: Option<TagCatalog>,
    catalog_generation: u64,
    catalog_group_cache: Option<CatalogGroupCache>,
    project: PluginProject,
    mandrake_bin: PathBuf,
    search_query: String,
    focus_search: bool,
    origin_filter: OriginFilter,
    project_search: String,
    show_all_tags_panel: bool,
    show_active_plugin_panel: bool,
    selected_catalog_tag: Option<TagKey>,
    selected_project_tag: Option<TagKey>,
    open_tabs: Vec<OpenTab>,
    active_tab: Option<usize>,
    modal: Option<ModalDialog>,
    status_message: String,
    error_banner: Option<String>,
    launch_error_detail: Option<String>,
    picker_rx: Option<Receiver<PickerRequest>>,
    running: Option<RunningMandrake>,
    allow_close: bool,
    viewport: MeshViewport,
    mesh_sessions: HashMap<TagKey, MeshEditorSession>,
    tag_editors: HashMap<TagKey, TagEditorSession>,
    catalog_revision: u64,
}

impl BallisticApp {
    pub fn new(initial_game_dir: Option<PathBuf>, initial_plugin: Option<PathBuf>) -> Self {
        Self::new_with_wgpu(initial_game_dir, initial_plugin, None)
    }

    pub fn new_with_wgpu(
        initial_game_dir: Option<PathBuf>,
        initial_plugin: Option<PathBuf>,
        wgpu_state: Option<egui_wgpu::RenderState>,
    ) -> Self {
        let game_dir = initial_game_dir
            .map(|p| normalize_myth3_dir(&p))
            .or_else(discover_myth3_dir);
        let mandrake_bin = resolve_mandrake_binary();

        let mut app = Self {
            game_dir: None,
            validation: DataDirValidation::Unconfigured,
            catalog: None,
            catalog_generation: 0,
            catalog_group_cache: None,
            project: PluginProject::new_empty(),
            mandrake_bin,
            search_query: String::new(),
            focus_search: false,
            origin_filter: OriginFilter::All,
            project_search: String::new(),
            show_all_tags_panel: true,
            show_active_plugin_panel: true,
            selected_catalog_tag: None,
            selected_project_tag: None,
            open_tabs: Vec::new(),
            active_tab: None,
            modal: None,
            status_message: "Ready".to_owned(),
            error_banner: None,
            launch_error_detail: None,
            picker_rx: None,
            running: None,
            allow_close: false,
            viewport: MeshViewport::new(wgpu_state),
            mesh_sessions: HashMap::new(),
            tag_editors: HashMap::new(),
            catalog_revision: 1,
        };

        if let Some(dir) = game_dir {
            app.set_game_dir(dir);
        }
        if let Some(plugin_path) = initial_plugin {
            app.open_plugin_path(&plugin_path);
        }

        app
    }

    pub fn viewport(&self) -> &MeshViewport {
        &self.viewport
    }

    pub fn viewport_mut(&mut self) -> &mut MeshViewport {
        &mut self.viewport
    }

    pub fn project_mut(&mut self) -> &mut PluginProject {
        &mut self.project
    }

    pub fn open_tab(&mut self, ctx: &egui::Context, key: TagKey) {
        self.open_or_focus_tab(ctx, key);
    }

    pub fn mesh_session_mut(&mut self, key: TagKey) -> Option<&mut MeshEditorSession> {
        self.mesh_sessions.get_mut(&key)
    }

    fn bump_scene_revision(&mut self) {
        self.catalog_revision = self.catalog_revision.wrapping_add(1);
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
        style.spacing.item_spacing = Vec2::new(6.0, 4.0);
        style.spacing.button_padding = Vec2::new(8.0, 4.0);
        style.spacing.interact_size.y = 22.0;
        ctx.set_global_style(style);
    }

    pub fn render_root_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.poll_background_tasks(&ctx);
        self.handle_shortcuts(&ctx);

        egui::Panel::top("ballistic_menu_bar")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(24, 27, 34))
                    .inner_margin(Margin::symmetric(8, 4))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(42, 47, 58))),
            )
            .show(ui, |ui| {
                self.render_menu_bar(ui);
            });

        egui::Panel::top("ballistic_toolbar")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(28, 31, 39))
                    .inner_margin(Margin::symmetric(10, 6))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(42, 47, 58))),
            )
            .show(ui, |ui| {
                self.render_toolbar(ui);
            });

        egui::Panel::bottom("ballistic_status_bar")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(24, 27, 34))
                    .inner_margin(Margin::symmetric(10, 4))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(42, 47, 58))),
            )
            .show(ui, |ui| {
                self.render_status_bar(ui);
            });

        if self.show_all_tags_panel {
            egui::Panel::left("ballistic_all_tags")
                .default_size(240.0)
                .size_range(180.0..=480.0)
                .frame(
                    egui::Frame::new()
                        .fill(Color32::from_rgb(22, 25, 31))
                        .inner_margin(Margin::same(10))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(42, 47, 58))),
                )
                .show(ui, |ui| {
                    self.render_catalog_panel(ui);
                });
        }

        if self.show_active_plugin_panel {
            egui::Panel::right("ballistic_active_plugin")
                .default_size(240.0)
                .size_range(180.0..=480.0)
                .frame(
                    egui::Frame::new()
                        .fill(Color32::from_rgb(22, 25, 31))
                        .inner_margin(Margin::same(10))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(42, 47, 58))),
                )
                .show(ui, |ui| {
                    self.render_project_panel(ui);
                });
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(18, 20, 25))
                    .inner_margin(Margin::same(12)),
            )
            .show(ui, |ui| {
                self.render_central_workspace(ui);
            });

        self.render_modals(&ctx);
    }
}

impl eframe::App for BallisticApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {}

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render_root_ui(ui);
    }
}

fn origin_color(origin: &TagOrigin) -> Color32 {
    match origin {
        TagOrigin::Base(_) => Color32::from_rgb(64, 72, 86),
        TagOrigin::Patch(_) => Color32::from_rgb(142, 98, 34),
        TagOrigin::Plugin(_) => Color32::from_rgb(46, 92, 152),
        TagOrigin::Local => Color32::from_rgb(46, 124, 72),
        TagOrigin::Project => Color32::from_rgb(112, 68, 156),
    }
}

fn badge(ui: &mut egui::Ui, text: &str, fill: Color32) {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(Color32::WHITE));
        });
}

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}
