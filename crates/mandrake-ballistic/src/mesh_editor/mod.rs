mod commands;
mod palette_sidebar;
mod tools_sidebar;
mod viewport_input;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const MESH_LINT_DEBOUNCE: Duration = Duration::from_millis(250);

use anyhow::Result;
use egui::{Color32, Pos2};
use mandrake_common::FourCC;
use mandrake_m3_in_m2::{TeamPointBudget, TeamPointImbalance};
use mandrake_tag::m3::M3EditableMesh;

use crate::catalog::TagKey;
use crate::colormap_paint::{
    ColormapBrushMode, ColormapBrushSettings, ColormapBrushShape, ColormapCanvas, PixelRect,
};
use crate::lightmap_bake::{BakedLightmap, LightmapBakeOptions};
use crate::map_actions_ui::MapActionsEditorState;
use crate::map_linter::{LintFilterState, LintReport, LintTarget};
use crate::map_script::{ScriptCompileError, compile_map_actions, decompile_map_actions};
use crate::mesh_edit::{
    BandGridSession, BrushSettings, BrushShape, CellPaintStroke, MarkerDragSession, MeshEditTool,
    PullGridSession, SmoothGridSession,
};
use crate::overlays::{BrushCursorOverlay, TERRAIN_TYPES};
use crate::picking::MeshPickHit;
use crate::undo::{MeshEditCommand, MeshSyncScope, MeshUndoStack};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MeshBottomDrawer {
    #[default]
    None,
    Details,
    MapActions,
    Problems,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColormapAccess {
    MissingTag,
    ReadOnly(TagKey),
    Editable(TagKey),
}

#[derive(Clone, Debug)]
pub enum ActiveViewportDrag {
    None,
    PullGrid {
        session: PullGridSession,
        anchor_world: [f32; 3],
        start_y: f32,
        start_screen_y: f32,
        last_delta: f32,
    },
    SmoothGrid {
        session: SmoothGridSession,
        anchor_world: [f32; 3],
        start_y: f32,
        start_screen_y: f32,
        last_delta: f32,
    },
    BandGridMarquee {
        start: Pos2,
        current: Pos2,
        base_selection: HashSet<usize>,
        remove: bool,
    },
    BandGridElevate {
        session: BandGridSession,
        anchor_world: [f32; 3],
        start_y: f32,
        start_screen_y: f32,
        last_delta: f32,
    },
    TerrainPaint {
        stroke: CellPaintStroke,
    },
    WaterPaint {
        stroke: CellPaintStroke,
        enable: bool,
    },
    MarkerMarquee {
        start: Pos2,
        current: Pos2,
        base_selection: HashSet<usize>,
        remove: bool,
    },
    MarkerMoveXZ {
        session: MarkerDragSession,
        plane_y: f32,
        start_col: f32,
        start_row: f32,
        last_offset: [f32; 2],
    },
    MarkerElevateZ {
        session: MarkerDragSession,
        anchor_world: [f32; 3],
        start_y: f32,
        start_screen_y: f32,
        last_delta: f32,
    },
    MarkerRotateYaw {
        session: MarkerDragSession,
        start_screen_x: f32,
        last_delta_deg: f32,
    },
    ColormapPaint {
        last_cell: Option<(f32, f32)>,
    },
}

#[derive(Clone, Debug)]
pub enum MeshUiAction {
    CopyMeshToPlugin,
    CopyColormapToPlugin,
    PersistAndSync {
        scope: MeshSyncScope,
        status: String,
    },
    LiveSync(MeshSyncScope),
    UploadColormapRegion(PixelRect),
    CommitColormapTiles {
        status: String,
    },
    SyncColormapFromUndo {
        rects: Vec<PixelRect>,
        status: String,
    },
    OpenBakeLightmapModal,
    JumpToLintTarget(LintTarget),
    OpenEditMarkerDialog,
    OpenNewPaletteDialog,
    OpenEditPaletteDialog(usize),
    ConvertMeshToNativeM2,
    ImportMapActions,
    ExportMapActions,
    Undo,
    Redo,
    StatusMessage(String),
    ReadOnlyBlocked,
}

#[derive(Clone, Debug)]
pub struct M2PaletteRowInfo {
    pub original_tag: FourCC,
    pub resolved_m2_tag: FourCC,
    pub unit_name: String,
    pub point_cost: i16,
    pub is_missing: bool,
}

#[derive(Clone, Debug)]
pub struct M2PaletteSidebarView {
    pub budgets: Vec<TeamPointBudget>,
    pub imbalance: Option<TeamPointImbalance>,
    pub native_m2_units: bool,
    pub unit_rows: HashMap<usize, M2PaletteRowInfo>,
}

pub struct MeshEditorSession {
    pub editable: M3EditableMesh,
    pub undo: MeshUndoStack,
    pub tool: MeshEditTool,
    pub brush: BrushSettings,
    pub colormap_brush: ColormapBrushSettings,
    pub colormap_canvas: Option<ColormapCanvas>,
    pub colormap_error: Option<String>,
    pub colormap_quality: u8,
    pub lightmap_options: LightmapBakeOptions,
    pub last_baked_lightmap: Option<BakedLightmap>,
    pub last_baked_lightmap_options: Option<LightmapBakeOptions>,
    pub lightmap_preview_active: bool,
    pub lint_report: Option<LintReport>,
    pub lint_filter: LintFilterState,
    pub lint_dirty: bool,
    pub lint_dirty_since: Option<Instant>,
    pub water_erase_mode: bool,
    pub marker_place_mode: bool,
    pub selected_cells: HashSet<usize>,
    pub selected_markers: HashSet<usize>,
    pub selected_palette: Option<usize>,
    pub palette_type_filter: Option<i16>,
    pub show_palette_sidebar: bool,
    pub bottom_drawer: MeshBottomDrawer,
    pub hover_hit: Option<MeshPickHit>,
    pub active_drag: ActiveViewportDrag,
    pub script_text: String,
    pub script_dirty: bool,
    pub script_error: Option<ScriptCompileError>,
    pub script_action_count: usize,
    pub map_actions_ui: MapActionsEditorState,
}

impl MeshEditorSession {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let editable = M3EditableMesh::from_bytes(data)?;
        let script_text = decompile_map_actions(&editable.map_actions);
        let script_action_count = editable.map_actions.actions.len();
        let selected_palette = if editable.mesh.palettes.is_empty() {
            None
        } else {
            Some(0)
        };
        Ok(Self {
            editable,
            undo: MeshUndoStack::default(),
            tool: MeshEditTool::PullGrid,
            brush: BrushSettings::default(),
            colormap_brush: ColormapBrushSettings::default(),
            colormap_canvas: None,
            colormap_error: None,
            colormap_quality: 85,
            lightmap_options: LightmapBakeOptions::default(),
            last_baked_lightmap: None,
            last_baked_lightmap_options: None,
            lightmap_preview_active: false,
            lint_report: None,
            lint_filter: LintFilterState::default(),
            lint_dirty: true,
            lint_dirty_since: None,
            water_erase_mode: false,
            marker_place_mode: false,
            selected_cells: HashSet::new(),
            selected_markers: HashSet::new(),
            selected_palette,
            palette_type_filter: None,
            show_palette_sidebar: false,
            bottom_drawer: MeshBottomDrawer::None,
            hover_hit: None,
            active_drag: ActiveViewportDrag::None,
            script_text,
            script_dirty: false,
            script_error: None,
            script_action_count,
            map_actions_ui: MapActionsEditorState {
                selected_action: (script_action_count > 0).then_some(0),
                ..MapActionsEditorState::default()
            },
        })
    }

    pub fn reload_from_bytes(&mut self, data: &[u8]) -> Result<()> {
        let editable = M3EditableMesh::from_bytes(data)?;
        self.editable = editable;
        self.undo.clear();
        self.colormap_canvas = None;
        self.colormap_error = None;
        self.last_baked_lightmap = None;
        self.last_baked_lightmap_options = None;
        self.lightmap_preview_active = false;
        self.lint_report = None;
        self.lint_dirty = true;
        self.lint_dirty_since = None;
        self.selected_cells.clear();
        self.selected_markers.clear();
        self.active_drag = ActiveViewportDrag::None;
        self.selected_palette = if self.editable.mesh.palettes.is_empty() {
            None
        } else {
            Some(0)
        };
        self.reload_script_from_mesh();
        self.map_actions_ui.bump_revision();
        self.map_actions_ui.pending_point_pick = None;
        self.map_actions_ui.pending_edit = None;
        self.ensure_selected_action_valid();
        Ok(())
    }

    pub fn mark_lint_dirty(&mut self) {
        self.lint_dirty = true;
        self.lint_dirty_since = Some(Instant::now());
    }

    pub fn debounced_lint_wait(&self, now: Instant) -> Option<Duration> {
        if self.lint_report.is_none() {
            return Some(Duration::ZERO);
        }
        if !self.lint_dirty {
            return None;
        }
        let Some(since) = self.lint_dirty_since else {
            return Some(Duration::ZERO);
        };
        let elapsed = now.saturating_duration_since(since);
        if elapsed >= MESH_LINT_DEBOUNCE {
            Some(Duration::ZERO)
        } else {
            Some(MESH_LINT_DEBOUNCE.saturating_sub(elapsed))
        }
    }

    pub fn invalidate_colormap_cache(&mut self) {
        self.colormap_canvas = None;
        self.colormap_error = None;
        self.undo.prune_colormap_commands();
    }

    pub fn invalidate_baked_lightmap(&mut self) {
        self.last_baked_lightmap = None;
        self.last_baked_lightmap_options = None;
    }

    pub fn apply_colormap_stroke_points(
        &mut self,
        points: &[(f32, f32)],
        actions: &mut Vec<MeshUiAction>,
    ) -> usize {
        let cw = self.editable.mesh.cell_width;
        let ch = self.editable.mesh.cell_height;
        let Some(canvas) = self.colormap_canvas.as_mut() else {
            return 0;
        };
        canvas.begin_stroke();
        let mut merged_rect: Option<PixelRect> = None;
        for &(col, row) in points {
            if let Some(rect) = canvas.apply_dab(col, row, cw, ch, &self.colormap_brush) {
                merged_rect = Some(match merged_rect {
                    Some(prev) => merge_pixel_rects(prev, rect),
                    None => rect,
                });
            }
        }
        if let Some(rect) = merged_rect {
            actions.push(MeshUiAction::UploadColormapRegion(rect));
        }
        let patches = canvas.finish_stroke();
        let count = patches.len();
        if !patches.is_empty() {
            let label = format!("Colormap {}", self.colormap_brush.mode.label());
            self.undo.push(MeshEditCommand::ColormapTiles {
                label: label.clone(),
                tiles: patches,
            });
            actions.push(MeshUiAction::CommitColormapTiles {
                status: format!("{label} ({count} tile(s))"),
            });
        }
        count
    }

    pub fn reload_script_from_mesh(&mut self) {
        self.script_text = decompile_map_actions(&self.editable.map_actions);
        self.script_dirty = false;
        self.script_error = None;
        self.script_action_count = self.editable.map_actions.actions.len();
    }

    pub fn validate_script(&mut self) {
        match compile_map_actions(&self.script_text) {
            Ok(compiled) => {
                self.script_error = None;
                self.script_action_count = compiled.actions.len();
            }
            Err(err) => {
                self.script_error = Some(err);
            }
        }
    }

    pub fn apply_script_to_mesh(&mut self) -> std::result::Result<MeshSyncScope, String> {
        let compiled = compile_map_actions(&self.script_text).map_err(|e| {
            self.script_error = Some(e.clone());
            e.to_string()
        })?;
        self.script_error = None;
        self.script_action_count = compiled.actions.len();
        let before = self.editable.map_actions.clone();
        self.editable.map_actions = compiled.clone();
        self.map_actions_ui.bump_revision();
        self.undo.push(MeshEditCommand::MapActions {
            label: "Edit Map Actions".to_owned(),
            before,
            after: compiled,
        });
        self.script_dirty = false;
        Ok(MeshSyncScope::MAP_ACTIONS)
    }

    pub fn set_tool(&mut self, tool: MeshEditTool) {
        self.tool = tool;
        self.active_drag = ActiveViewportDrag::None;
        if tool == MeshEditTool::BandMarkers {
            self.show_palette_sidebar = true;
        }
    }

    pub fn cycle_tool(&mut self) {
        let next = self.tool.cycle_next();
        self.set_tool(next);
    }

    pub fn current_marquee(&self) -> Option<(Pos2, Pos2, Color32)> {
        match &self.active_drag {
            ActiveViewportDrag::BandGridMarquee {
                start,
                current,
                remove,
                ..
            }
            | ActiveViewportDrag::MarkerMarquee {
                start,
                current,
                remove,
                ..
            } => {
                let color = if *remove {
                    Color32::from_rgb(245, 92, 92)
                } else {
                    Color32::from_rgb(250, 224, 72)
                };
                Some((*start, *current, color))
            }
            _ => None,
        }
    }

    pub fn current_brush_cursor(&self) -> Option<BrushCursorOverlay> {
        if !self.tool.uses_brush_cursor() {
            return None;
        }
        let hit = self.hover_hit?;
        if self.tool == MeshEditTool::ColormapPaint {
            let cw = f32::from(self.editable.mesh.cell_width).max(1.0);
            let canvas_w = self.colormap_canvas.as_ref().map_or_else(
                || (usize::from(self.editable.mesh.submesh_w) * 256).max(1) as f32,
                |c| c.width().max(1) as f32,
            );
            let px_per_cell = (canvas_w / cw).max(1.0);
            let radius = (self.colormap_brush.radius_px / px_per_cell).max(0.15);
            let shape = match self.colormap_brush.shape {
                ColormapBrushShape::Round => BrushShape::Round,
                ColormapBrushShape::Square => BrushShape::Square,
            };
            let color = match self.colormap_brush.mode {
                ColormapBrushMode::Eyedropper => [0.25, 0.92, 1.0, 0.98],
                ColormapBrushMode::Smudge => [1.0, 0.78, 0.25, 0.98],
                ColormapBrushMode::Paint | ColormapBrushMode::Tint => [
                    f32::from(self.colormap_brush.color[0]) / 255.0,
                    f32::from(self.colormap_brush.color[1]) / 255.0,
                    f32::from(self.colormap_brush.color[2]) / 255.0,
                    0.98,
                ],
            };
            return Some(BrushCursorOverlay {
                center_col: hit.col,
                center_row: hit.row,
                radius,
                softness: self.colormap_brush.softness,
                shape,
                grid_kind: crate::overlays::GridOverlayKind::Render,
                default_media_height: self.brush.target_media_height,
                color,
            });
        }
        let (grid_kind, color) = match self.tool {
            MeshEditTool::PullGrid => (
                self.brush.click_target.to_grid_overlay_kind(),
                [0.24, 0.94, 0.45, 0.95],
            ),
            MeshEditTool::SmoothGrid => (
                self.brush.click_target.to_grid_overlay_kind(),
                [0.32, 0.80, 1.0, 0.95],
            ),
            MeshEditTool::TerrainType => {
                let rgb = TERRAIN_TYPES[usize::from(self.brush.target_terrain_type) & 0xf].color;
                (
                    self.brush.click_target.to_grid_overlay_kind(),
                    [rgb[0], rgb[1], rgb[2], 0.98],
                )
            }
            MeshEditTool::WaterMedia => (
                crate::overlays::GridOverlayKind::Media,
                if self.water_erase_mode {
                    [1.0, 0.36, 0.32, 0.95]
                } else {
                    [0.22, 0.72, 1.0, 0.95]
                },
            ),
            _ => return None,
        };
        let softness = match self.tool {
            MeshEditTool::PullGrid | MeshEditTool::SmoothGrid => self.brush.softness,
            _ => 0.0,
        };
        Some(BrushCursorOverlay {
            center_col: hit.col,
            center_row: hit.row,
            radius: self.brush.radius,
            softness,
            shape: self.brush.shape,
            grid_kind,
            default_media_height: self.brush.target_media_height,
            color,
        })
    }

    pub fn hover_status_text(&self) -> Option<String> {
        let hit = self.hover_hit?;
        let cell = self.editable.mesh.cell_at(hit.cell_c, hit.cell_r)?;
        let (hi_t, lo_t) = cell.terrain_types();
        let t = if hit.tri_is_low_nibble { lo_t } else { hi_t };
        let tname = TERRAIN_TYPES[usize::from(t) & 0xf].name;
        Some(format!(
            "Cell ({}, {})  phys={:.2}  ren={:.2}  med={:.2}  [{tname}]",
            hit.cell_c,
            hit.cell_r,
            f32::from(cell.physical_height) / 512.0,
            mandrake_m3_render::m3_cell_render_height(cell) as f32 / 512.0,
            f32::from(cell.media_height) / 512.0,
        ))
    }
}

pub(super) fn merge_pixel_rects(a: PixelRect, b: PixelRect) -> PixelRect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = a.x.saturating_add(a.width).max(b.x.saturating_add(b.width));
    let y1 =
        a.y.saturating_add(a.height)
            .max(b.y.saturating_add(b.height));
    PixelRect {
        x: x0,
        y: y0,
        width: x1.saturating_sub(x0),
        height: y1.saturating_sub(y0),
    }
}
