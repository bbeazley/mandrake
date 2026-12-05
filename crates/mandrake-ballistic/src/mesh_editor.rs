use std::collections::HashSet;

use anyhow::Result;
use egui::{
    Color32, CornerRadius, Margin, PointerButton, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use mandrake_common::FourCC;
use mandrake_tag::m3::M3EditableMesh;

use crate::camera::EditorCamera;
use crate::map_script::{ScriptCompileError, compile_map_actions, decompile_map_actions};
use crate::mesh_edit::{
    AxisMode, BandGridSession, BrushSettings, BrushShape, CellPaintStroke, MarkerDragSession,
    MeshEditTool, PALETTE_TYPE_OPTIONS, PullGridSession, SmoothGridSession,
    cmd_auto_set_media_terrain_type, cmd_clear_pitch_and_roll, cmd_delete_markers,
    cmd_delete_palette, cmd_place_marker, cmd_raise_mesh_edges, cmd_set_physical_to_render,
    cmd_set_render_to_physical, palette_marker_counts, palette_type_label, palette_type_tag_group,
    select_markers_for_palette, select_markers_for_team_group,
};
use crate::overlays::{BrushCursorOverlay, MarkerOverlayInput, TERRAIN_TYPES};
use crate::picking::{
    ClickTarget, MeshPickHit, cells_in_screen_rect, markers_in_screen_rect, pick_marker,
    pick_mesh_grid, ray_horizontal_plane_xz, ray_vertical_axis_y,
};
use crate::undo::{MeshEditCommand, MeshSyncScope, MeshUndoStack};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MeshBottomDrawer {
    #[default]
    None,
    Details,
    MapActions,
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
}

#[derive(Clone, Debug)]
pub enum MeshUiAction {
    CopyMeshToPlugin,
    PersistAndSync {
        scope: MeshSyncScope,
        status: String,
    },
    LiveSync(MeshSyncScope),
    OpenEditMarkerDialog,
    OpenNewPaletteDialog,
    OpenEditPaletteDialog(usize),
    ImportMapActions,
    ExportMapActions,
    StatusMessage(String),
    ReadOnlyBlocked,
}

pub struct MeshEditorSession {
    pub editable: M3EditableMesh,
    pub undo: MeshUndoStack,
    pub tool: MeshEditTool,
    pub brush: BrushSettings,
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
        })
    }

    pub fn reload_from_bytes(&mut self, data: &[u8]) -> Result<()> {
        let editable = M3EditableMesh::from_bytes(data)?;
        self.editable = editable;
        self.undo.clear();
        self.selected_cells.clear();
        self.selected_markers.clear();
        self.active_drag = ActiveViewportDrag::None;
        self.selected_palette = if self.editable.mesh.palettes.is_empty() {
            None
        } else {
            Some(0)
        };
        self.reload_script_from_mesh();
        Ok(())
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

    pub fn run_undo(&mut self, actions: &mut Vec<MeshUiAction>) {
        if let Some((label, scope)) = self.undo.undo(&mut self.editable) {
            self.clamp_selections();
            if scope.map_actions {
                self.reload_script_from_mesh();
            }
            actions.push(MeshUiAction::PersistAndSync {
                scope,
                status: format!("Undo: {label}"),
            });
        }
    }

    pub fn run_redo(&mut self, actions: &mut Vec<MeshUiAction>) {
        if let Some((label, scope)) = self.undo.redo(&mut self.editable) {
            self.clamp_selections();
            if scope.map_actions {
                self.reload_script_from_mesh();
            }
            actions.push(MeshUiAction::PersistAndSync {
                scope,
                status: format!("Redo: {label}"),
            });
        }
    }

    pub fn run_f1_render_eq_physical(&mut self, actions: &mut Vec<MeshUiAction>) {
        let cmd = cmd_set_render_to_physical(&mut self.editable, &self.selected_cells);
        if !cmd.is_noop() {
            self.undo.push(cmd);
            actions.push(MeshUiAction::PersistAndSync {
                scope: MeshSyncScope::TERRAIN,
                status: "F1: Set Render Height = Physical Height".to_owned(),
            });
        }
    }

    pub fn run_f2_physical_eq_render(&mut self, actions: &mut Vec<MeshUiAction>) {
        let cmd = cmd_set_physical_to_render(
            &mut self.editable,
            &self.selected_cells,
            self.brush.modify.markers_with_mesh,
        );
        if !cmd.is_noop() {
            let sync_markers = matches!(
                &cmd,
                MeshEditCommand::Cells { marker_heights, .. } if !marker_heights.is_empty()
            );
            self.undo.push(cmd);
            actions.push(MeshUiAction::PersistAndSync {
                scope: MeshSyncScope {
                    terrain: true,
                    water: false,
                    markers: sync_markers,
                    map_actions: false,
                },
                status: "F2: Set Physical Height = Render Height".to_owned(),
            });
        }
    }

    pub fn run_f3_auto_media_terrain(&mut self, actions: &mut Vec<MeshUiAction>) {
        let cmd = cmd_auto_set_media_terrain_type(&mut self.editable, &self.selected_cells);
        if !cmd.is_noop() {
            self.undo.push(cmd);
            actions.push(MeshUiAction::PersistAndSync {
                scope: MeshSyncScope::TERRAIN,
                status: "F3: Auto-set Terrain Type for Media depth".to_owned(),
            });
        } else {
            actions.push(MeshUiAction::StatusMessage(
                "F3: No submerged media cells required terrain-type updates".to_owned(),
            ));
        }
    }

    pub fn run_f5_raise_edges(&mut self, actions: &mut Vec<MeshUiAction>) {
        let cmd = cmd_raise_mesh_edges(&mut self.editable, self.brush.modify.markers_with_mesh);
        if !cmd.is_noop() {
            let sync_markers = matches!(
                &cmd,
                MeshEditCommand::Cells { marker_heights, .. } if !marker_heights.is_empty()
            );
            self.undo.push(cmd);
            actions.push(MeshUiAction::PersistAndSync {
                scope: MeshSyncScope {
                    terrain: true,
                    water: false,
                    markers: sync_markers,
                    map_actions: false,
                },
                status: "F5: Raised mesh edges".to_owned(),
            });
        }
    }

    pub fn run_clear_pitch_roll(&mut self, actions: &mut Vec<MeshUiAction>) {
        let cmd = cmd_clear_pitch_and_roll(&mut self.editable, &self.selected_markers);
        if !cmd.is_noop() {
            self.undo.push(cmd);
            actions.push(MeshUiAction::PersistAndSync {
                scope: MeshSyncScope::MARKERS,
                status: "Cleared pitch and roll".to_owned(),
            });
        }
    }

    pub fn run_delete_selected_markers(&mut self, actions: &mut Vec<MeshUiAction>) {
        if self.selected_markers.is_empty() {
            return;
        }
        let count = self.selected_markers.len();
        let cmd = cmd_delete_markers(&mut self.editable, &self.selected_markers);
        self.selected_markers.clear();
        if !cmd.is_noop() {
            self.undo.push(cmd);
            actions.push(MeshUiAction::PersistAndSync {
                scope: MeshSyncScope::MARKERS,
                status: format!("Deleted {count} marker(s)"),
            });
        }
    }

    fn clamp_selections(&mut self) {
        let max_c = self.editable.mesh.cells.len();
        self.selected_cells.retain(|&i| i < max_c);
        let max_m = self.editable.mesh.markers.len();
        self.selected_markers.retain(|&i| i < max_m);
        if let Some(p) = self.selected_palette
            && p >= self.editable.mesh.palettes.len()
        {
            self.selected_palette = self.editable.mesh.palettes.len().checked_sub(1);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_viewport_input(
        &mut self,
        rect: Rect,
        response: &egui::Response,
        ctx: &egui::Context,
        camera: &EditorCamera,
        markers: &[MarkerOverlayInput],
        is_read_only: bool,
        actions: &mut Vec<MeshUiAction>,
    ) {
        let viewport_px = [rect.width().max(1.0), rect.height().max(1.0)];
        let effective_click_target = match self.tool {
            MeshEditTool::WaterMedia => ClickTarget::Media,
            MeshEditTool::TerrainType | MeshEditTool::BandMarkers => {
                if self.brush.click_target == ClickTarget::None {
                    ClickTarget::Render
                } else {
                    self.brush.click_target
                }
            }
            _ => self.brush.click_target,
        };

        let pointer_pos = response
            .hover_pos()
            .or_else(|| ctx.input(|i| i.pointer.interact_pos()));

        if let Some(pos) = pointer_pos
            && rect.contains(pos)
        {
            let local = [pos.x - rect.min.x, pos.y - rect.min.y];
            self.hover_hit = pick_mesh_grid(
                &self.editable.mesh,
                camera,
                local,
                viewport_px,
                effective_click_target,
                self.brush.target_media_height,
            );
        } else if matches!(self.active_drag, ActiveViewportDrag::None) {
            self.hover_hit = None;
        }

        let modifiers = ctx.input(|i| i.modifiers);
        let primary_down = ctx.input(|i| i.pointer.button_down(PointerButton::Primary));
        let primary_pressed =
            response.hovered() && ctx.input(|i| i.pointer.button_pressed(PointerButton::Primary));
        let primary_released = ctx.input(|i| i.pointer.button_released(PointerButton::Primary));

        if response.double_clicked_by(PointerButton::Primary)
            && self.tool == MeshEditTool::BandMarkers
            && let Some(pos) = pointer_pos
            && rect.contains(pos)
        {
            let local = [pos.x - rect.min.x, pos.y - rect.min.y];
            if let Some(m_idx) = pick_marker(markers, camera, local, viewport_px) {
                self.selected_markers.clear();
                self.selected_markers.insert(m_idx);
                if is_read_only {
                    actions.push(MeshUiAction::ReadOnlyBlocked);
                } else {
                    actions.push(MeshUiAction::OpenEditMarkerDialog);
                }
                return;
            }
        }

        if primary_pressed
            && let Some(pos) = pointer_pos
            && rect.contains(pos)
        {
            let local = [pos.x - rect.min.x, pos.y - rect.min.y];

            if self.tool == MeshEditTool::BandMarkers
                && modifiers.alt
                && let Some(m_idx) = pick_marker(markers, camera, local, viewport_px)
            {
                let group = select_markers_for_team_group(&self.editable, m_idx);
                if modifiers.shift {
                    self.selected_markers.extend(group);
                } else {
                    self.selected_markers = group;
                }
                actions.push(MeshUiAction::StatusMessage(format!(
                    "Selected {} marker(s) in team/palette group",
                    self.selected_markers.len()
                )));
                return;
            }
            if modifiers.alt {
                return;
            }

            if is_read_only {
                match self.tool {
                    MeshEditTool::BandMarkers => {
                        if let Some(m_idx) = pick_marker(markers, camera, local, viewport_px) {
                            if modifiers.shift {
                                if !self.selected_markers.remove(&m_idx) {
                                    self.selected_markers.insert(m_idx);
                                }
                            } else {
                                self.selected_markers.clear();
                                self.selected_markers.insert(m_idx);
                            }
                            actions.push(MeshUiAction::ReadOnlyBlocked);
                            return;
                        }
                    }
                    _ => {
                        actions.push(MeshUiAction::ReadOnlyBlocked);
                        return;
                    }
                }
                actions.push(MeshUiAction::ReadOnlyBlocked);
                return;
            }

            match self.tool {
                MeshEditTool::PullGrid => {
                    if let Some(hit) = self.hover_hit
                        && let Some(session) =
                            PullGridSession::begin(&self.editable, hit.col, hit.row, self.brush)
                    {
                        let start_y =
                            ray_vertical_axis_y(camera, local, viewport_px, hit.world_pos)
                                .unwrap_or(hit.world_pos[1]);
                        self.active_drag = ActiveViewportDrag::PullGrid {
                            session,
                            anchor_world: hit.world_pos,
                            start_y,
                            start_screen_y: local[1],
                            last_delta: 0.0,
                        };
                    }
                }
                MeshEditTool::SmoothGrid => {
                    if let Some(hit) = self.hover_hit
                        && let Some(session) =
                            SmoothGridSession::begin(&self.editable, hit.col, hit.row, self.brush)
                    {
                        let start_y =
                            ray_vertical_axis_y(camera, local, viewport_px, hit.world_pos)
                                .unwrap_or(hit.world_pos[1]);
                        self.active_drag = ActiveViewportDrag::SmoothGrid {
                            session,
                            anchor_world: hit.world_pos,
                            start_y,
                            start_screen_y: local[1],
                            last_delta: 0.0,
                        };
                    }
                }
                MeshEditTool::BandGrid => {
                    let cw = usize::from(self.editable.mesh.cell_width);
                    let hit_selected = self
                        .hover_hit
                        .is_some_and(|h| self.selected_cells.contains(&(h.cell_r * cw + h.cell_c)));
                    if hit_selected && !modifiers.shift && !modifiers.command {
                        if let Some(hit) = self.hover_hit
                            && let Some(session) = BandGridSession::begin(
                                &self.editable,
                                &self.selected_cells,
                                self.brush,
                            )
                        {
                            let start_y =
                                ray_vertical_axis_y(camera, local, viewport_px, hit.world_pos)
                                    .unwrap_or(hit.world_pos[1]);
                            self.active_drag = ActiveViewportDrag::BandGridElevate {
                                session,
                                anchor_world: hit.world_pos,
                                start_y,
                                start_screen_y: local[1],
                                last_delta: 0.0,
                            };
                        }
                    } else {
                        let base_selection = if modifiers.shift || modifiers.command {
                            self.selected_cells.clone()
                        } else {
                            self.selected_cells.clear();
                            HashSet::new()
                        };
                        self.active_drag = ActiveViewportDrag::BandGridMarquee {
                            start: pos,
                            current: pos,
                            base_selection,
                            remove: modifiers.command,
                        };
                    }
                }
                MeshEditTool::TerrainType => {
                    let mut stroke = CellPaintStroke::new("Paint Terrain Type", false);
                    if let Some(hit) = self.hover_hit
                        && stroke.paint_terrain_type(
                            &mut self.editable,
                            hit.col,
                            hit.row,
                            (hit.cell_c, hit.cell_r),
                            hit.tri_is_low_nibble,
                            self.brush.shape,
                            self.brush.radius,
                            self.brush.target_terrain_type,
                        )
                    {
                        actions.push(MeshUiAction::LiveSync(MeshSyncScope::TERRAIN));
                    }
                    self.active_drag = ActiveViewportDrag::TerrainPaint { stroke };
                }
                MeshEditTool::WaterMedia => {
                    let enable = !self.water_erase_mode && !modifiers.shift;
                    let mut stroke = CellPaintStroke::new(
                        if enable { "Paint Media" } else { "Clear Media" },
                        true,
                    );
                    if let Some(hit) = self.hover_hit
                        && stroke.paint_water(
                            &mut self.editable,
                            hit.col,
                            hit.row,
                            self.brush.shape,
                            self.brush.radius,
                            self.brush.target_media_height,
                            enable,
                        )
                    {
                        actions.push(MeshUiAction::LiveSync(MeshSyncScope::TERRAIN_AND_WATER));
                    }
                    self.active_drag = ActiveViewportDrag::WaterPaint { stroke, enable };
                }
                MeshEditTool::BandMarkers => {
                    let want_place = self.marker_place_mode || modifiers.command;
                    if want_place {
                        if let Some(pal_idx) = self.selected_palette {
                            if let Some(hit) = pick_mesh_grid(
                                &self.editable.mesh,
                                camera,
                                local,
                                viewport_px,
                                ClickTarget::Physics,
                                self.brush.target_media_height,
                            ) && let Some((new_idx, cmd)) =
                                cmd_place_marker(&mut self.editable, pal_idx, hit.col, hit.row)
                            {
                                self.selected_markers.clear();
                                self.selected_markers.insert(new_idx);
                                self.undo.push(cmd);
                                actions.push(MeshUiAction::PersistAndSync {
                                    scope: MeshSyncScope::MARKERS,
                                    status: format!("Placed marker #{new_idx}"),
                                });
                            }
                        } else {
                            actions.push(MeshUiAction::StatusMessage(
                                "Select or create a Marker Palette entry first".to_owned(),
                            ));
                        }
                        return;
                    }

                    if let Some(m_idx) = pick_marker(markers, camera, local, viewport_px) {
                        if modifiers.shift {
                            if !self.selected_markers.remove(&m_idx) {
                                self.selected_markers.insert(m_idx);
                            }
                        } else if !self.selected_markers.contains(&m_idx) {
                            self.selected_markers.clear();
                            self.selected_markers.insert(m_idx);
                        }
                        if let Some(session) =
                            MarkerDragSession::begin(&self.editable, &self.selected_markers)
                            && let Some(m_overlay) = markers.get(m_idx)
                        {
                            if modifiers.shift {
                                let start_y = ray_vertical_axis_y(
                                    camera,
                                    local,
                                    viewport_px,
                                    m_overlay.world_pos,
                                )
                                .unwrap_or(m_overlay.world_pos[1]);
                                self.active_drag = ActiveViewportDrag::MarkerElevateZ {
                                    session,
                                    anchor_world: m_overlay.world_pos,
                                    start_y,
                                    start_screen_y: local[1],
                                    last_delta: 0.0,
                                };
                            } else {
                                let plane_y = m_overlay.world_pos[1];
                                let half_w = f32::from(self.editable.mesh.cell_width) * 0.5;
                                let half_d = f32::from(self.editable.mesh.cell_height) * 0.5;
                                let start_pt =
                                    ray_horizontal_plane_xz(camera, local, viewport_px, plane_y)
                                        .unwrap_or(m_overlay.world_pos);
                                self.active_drag = ActiveViewportDrag::MarkerMoveXZ {
                                    session,
                                    plane_y,
                                    start_col: half_w - start_pt[0],
                                    start_row: start_pt[2] + half_d,
                                    last_offset: [0.0, 0.0],
                                };
                            }
                        }
                    } else {
                        let base_selection = if modifiers.shift {
                            self.selected_markers.clone()
                        } else {
                            self.selected_markers.clear();
                            HashSet::new()
                        };
                        self.active_drag = ActiveViewportDrag::MarkerMarquee {
                            start: pos,
                            current: pos,
                            base_selection,
                            remove: false,
                        };
                    }
                }
            }
            return;
        }

        if primary_down
            && !matches!(self.active_drag, ActiveViewportDrag::None)
            && let Some(pos) = pointer_pos
        {
            let local = [pos.x - rect.min.x, pos.y - rect.min.y];
            match &mut self.active_drag {
                ActiveViewportDrag::PullGrid {
                    session,
                    anchor_world,
                    start_y,
                    start_screen_y,
                    last_delta,
                } => {
                    let delta = ray_vertical_axis_y(camera, local, viewport_px, *anchor_world)
                        .map(|y| y - *start_y)
                        .unwrap_or((*start_screen_y - local[1]) * 0.04)
                        .clamp(-40.0, 40.0);
                    if (delta - *last_delta).abs() > 1e-5 {
                        *last_delta = delta;
                        session.apply_delta(&mut self.editable, delta);
                        actions.push(MeshUiAction::LiveSync(MeshSyncScope {
                            terrain: true,
                            water: self.brush.modify.media,
                            markers: self.brush.modify.physics,
                            map_actions: false,
                        }));
                    }
                }
                ActiveViewportDrag::SmoothGrid {
                    session,
                    anchor_world,
                    start_y,
                    start_screen_y,
                    last_delta,
                } => {
                    let delta = ray_vertical_axis_y(camera, local, viewport_px, *anchor_world)
                        .map(|y| y - *start_y)
                        .unwrap_or((*start_screen_y - local[1]) * 0.04)
                        .clamp(-40.0, 40.0);
                    if (delta - *last_delta).abs() > 1e-5 {
                        *last_delta = delta;
                        session.apply_delta(&mut self.editable, delta);
                        actions.push(MeshUiAction::LiveSync(MeshSyncScope {
                            terrain: true,
                            water: self.brush.modify.media,
                            markers: self.brush.modify.physics,
                            map_actions: false,
                        }));
                    }
                }
                ActiveViewportDrag::BandGridMarquee {
                    start,
                    current,
                    base_selection,
                    remove,
                } => {
                    *current = pos;
                    let a = [start.x - rect.min.x, start.y - rect.min.y];
                    let b = [current.x - rect.min.x, current.y - rect.min.y];
                    let inside = cells_in_screen_rect(
                        &self.editable.mesh,
                        camera,
                        a,
                        b,
                        viewport_px,
                        effective_click_target,
                        self.brush.target_media_height,
                    );
                    let mut next = base_selection.clone();
                    if *remove {
                        for idx in inside {
                            next.remove(&idx);
                        }
                    } else {
                        next.extend(inside);
                    }
                    self.selected_cells = next;
                }
                ActiveViewportDrag::BandGridElevate {
                    session,
                    anchor_world,
                    start_y,
                    start_screen_y,
                    last_delta,
                } => {
                    let delta = ray_vertical_axis_y(camera, local, viewport_px, *anchor_world)
                        .map(|y| y - *start_y)
                        .unwrap_or((*start_screen_y - local[1]) * 0.04)
                        .clamp(-40.0, 40.0);
                    if (delta - *last_delta).abs() > 1e-5 {
                        *last_delta = delta;
                        session.apply_delta(&mut self.editable, delta);
                        actions.push(MeshUiAction::LiveSync(MeshSyncScope {
                            terrain: true,
                            water: self.brush.modify.media,
                            markers: self.brush.modify.physics,
                            map_actions: false,
                        }));
                    }
                }
                ActiveViewportDrag::TerrainPaint { stroke } => {
                    if let Some(hit) = self.hover_hit
                        && stroke.paint_terrain_type(
                            &mut self.editable,
                            hit.col,
                            hit.row,
                            (hit.cell_c, hit.cell_r),
                            hit.tri_is_low_nibble,
                            self.brush.shape,
                            self.brush.radius,
                            self.brush.target_terrain_type,
                        )
                    {
                        actions.push(MeshUiAction::LiveSync(MeshSyncScope::TERRAIN));
                    }
                }
                ActiveViewportDrag::WaterPaint { stroke, enable } => {
                    if let Some(hit) = self.hover_hit
                        && stroke.paint_water(
                            &mut self.editable,
                            hit.col,
                            hit.row,
                            self.brush.shape,
                            self.brush.radius,
                            self.brush.target_media_height,
                            *enable,
                        )
                    {
                        actions.push(MeshUiAction::LiveSync(MeshSyncScope::TERRAIN_AND_WATER));
                    }
                }
                ActiveViewportDrag::MarkerMarquee {
                    start,
                    current,
                    base_selection,
                    remove,
                } => {
                    *current = pos;
                    let a = [start.x - rect.min.x, start.y - rect.min.y];
                    let b = [current.x - rect.min.x, current.y - rect.min.y];
                    let inside = markers_in_screen_rect(markers, camera, a, b, viewport_px);
                    let mut next = base_selection.clone();
                    if *remove {
                        for idx in inside {
                            next.remove(&idx);
                        }
                    } else {
                        next.extend(inside);
                    }
                    self.selected_markers = next;
                }
                ActiveViewportDrag::MarkerMoveXZ {
                    session,
                    plane_y,
                    start_col,
                    start_row,
                    last_offset,
                } => {
                    if let Some(pt) = ray_horizontal_plane_xz(camera, local, viewport_px, *plane_y)
                    {
                        let half_w = f32::from(self.editable.mesh.cell_width) * 0.5;
                        let half_d = f32::from(self.editable.mesh.cell_height) * 0.5;
                        let dc = (half_w - pt[0]) - *start_col;
                        let dr = (pt[2] + half_d) - *start_row;
                        if (dc - last_offset[0]).abs() > 1e-5 || (dr - last_offset[1]).abs() > 1e-5
                        {
                            *last_offset = [dc, dr];
                            session.apply_translate_xz(&mut self.editable, dc, dr);
                            actions.push(MeshUiAction::LiveSync(MeshSyncScope::MARKERS));
                        }
                    }
                }
                ActiveViewportDrag::MarkerElevateZ {
                    session,
                    anchor_world,
                    start_y,
                    start_screen_y,
                    last_delta,
                } => {
                    let delta = ray_vertical_axis_y(camera, local, viewport_px, *anchor_world)
                        .map(|y| y - *start_y)
                        .unwrap_or((*start_screen_y - local[1]) * 0.04)
                        .clamp(-40.0, 40.0);
                    if (delta - *last_delta).abs() > 1e-5 {
                        *last_delta = delta;
                        session.apply_elevate_z(&mut self.editable, delta);
                        actions.push(MeshUiAction::LiveSync(MeshSyncScope::MARKERS));
                    }
                }
                ActiveViewportDrag::MarkerRotateYaw {
                    session,
                    start_screen_x,
                    last_delta_deg,
                } => {
                    let delta_deg = (local[0] - *start_screen_x) * 0.75;
                    if (delta_deg - *last_delta_deg).abs() > 1e-5 {
                        *last_delta_deg = delta_deg;
                        session.apply_rotate_yaw(&mut self.editable, delta_deg);
                        actions.push(MeshUiAction::LiveSync(MeshSyncScope::MARKERS));
                    }
                }
                ActiveViewportDrag::None => {}
            }
        }

        if primary_released && !matches!(self.active_drag, ActiveViewportDrag::None) {
            let drag = std::mem::replace(&mut self.active_drag, ActiveViewportDrag::None);
            match drag {
                ActiveViewportDrag::PullGrid { session, .. } => {
                    let cmd = session.finish(&self.editable);
                    if !cmd.is_noop() {
                        let scope = MeshSyncScope {
                            terrain: true,
                            water: self.brush.modify.media,
                            markers: self.brush.modify.physics,
                            map_actions: false,
                        };
                        self.undo.push(cmd);
                        actions.push(MeshUiAction::PersistAndSync {
                            scope,
                            status: "Applied Pull Grid".to_owned(),
                        });
                    }
                }
                ActiveViewportDrag::SmoothGrid { session, .. } => {
                    let cmd = session.finish(&self.editable);
                    if !cmd.is_noop() {
                        let scope = MeshSyncScope {
                            terrain: true,
                            water: self.brush.modify.media,
                            markers: self.brush.modify.physics,
                            map_actions: false,
                        };
                        self.undo.push(cmd);
                        actions.push(MeshUiAction::PersistAndSync {
                            scope,
                            status: "Applied Smooth / Unsmooth".to_owned(),
                        });
                    }
                }
                ActiveViewportDrag::BandGridElevate { session, .. } => {
                    let cmd = session.finish(&self.editable);
                    if !cmd.is_noop() {
                        let scope = MeshSyncScope {
                            terrain: true,
                            water: self.brush.modify.media,
                            markers: self.brush.modify.physics,
                            map_actions: false,
                        };
                        self.undo.push(cmd);
                        actions.push(MeshUiAction::PersistAndSync {
                            scope,
                            status: "Elevated selected cells".to_owned(),
                        });
                    }
                }
                ActiveViewportDrag::TerrainPaint { stroke } => {
                    let cmd = stroke.finish(&self.editable);
                    if !cmd.is_noop() {
                        self.undo.push(cmd);
                        actions.push(MeshUiAction::PersistAndSync {
                            scope: MeshSyncScope::TERRAIN,
                            status: "Painted Terrain Type".to_owned(),
                        });
                    }
                }
                ActiveViewportDrag::WaterPaint { stroke, enable } => {
                    let cmd = stroke.finish(&self.editable);
                    if !cmd.is_noop() {
                        self.undo.push(cmd);
                        actions.push(MeshUiAction::PersistAndSync {
                            scope: MeshSyncScope::TERRAIN_AND_WATER,
                            status: if enable {
                                "Painted Water / Media".to_owned()
                            } else {
                                "Cleared Water / Media".to_owned()
                            },
                        });
                    }
                }
                ActiveViewportDrag::MarkerMoveXZ { session, .. } => {
                    let cmd = session.finish(&self.editable, "Move Markers");
                    if !cmd.is_noop() {
                        self.undo.push(cmd);
                        actions.push(MeshUiAction::PersistAndSync {
                            scope: MeshSyncScope::MARKERS,
                            status: "Moved selected marker(s)".to_owned(),
                        });
                    }
                }
                ActiveViewportDrag::MarkerElevateZ { session, .. } => {
                    let cmd = session.finish(&self.editable, "Elevate Markers");
                    if !cmd.is_noop() {
                        self.undo.push(cmd);
                        actions.push(MeshUiAction::PersistAndSync {
                            scope: MeshSyncScope::MARKERS,
                            status: "Elevated selected marker(s)".to_owned(),
                        });
                    }
                }
                ActiveViewportDrag::MarkerRotateYaw { session, .. } => {
                    let cmd = session.finish(&self.editable, "Rotate Markers");
                    if !cmd.is_noop() {
                        self.undo.push(cmd);
                        actions.push(MeshUiAction::PersistAndSync {
                            scope: MeshSyncScope::MARKERS,
                            status: "Rotated selected marker(s)".to_owned(),
                        });
                    }
                }
                ActiveViewportDrag::BandGridMarquee { .. } => {
                    actions.push(MeshUiAction::StatusMessage(format!(
                        "Selected {} cell(s)",
                        self.selected_cells.len()
                    )));
                }
                ActiveViewportDrag::MarkerMarquee { .. } => {
                    actions.push(MeshUiAction::StatusMessage(format!(
                        "Selected {} marker(s)",
                        self.selected_markers.len()
                    )));
                }
                ActiveViewportDrag::None => {}
            }
        }
    }

    pub fn render_tools_sidebar(
        &mut self,
        ui: &mut egui::Ui,
        is_read_only: bool,
        actions: &mut Vec<MeshUiAction>,
    ) {
        egui::ScrollArea::vertical()
            .id_salt("mesh_tools_sidebar_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if is_read_only {
                    egui::Frame::new()
                        .fill(Color32::from_rgb(56, 38, 22))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(165, 114, 42)))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::same(6))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Read-Only Archive Mesh")
                                    .small()
                                    .strong()
                                    .color(Color32::from_rgb(255, 220, 150)),
                            );
                            if ui
                                .button(RichText::new("Copy Mesh to Active Plugin to Edit").small())
                                .clicked()
                            {
                                actions.push(MeshUiAction::CopyMeshToPlugin);
                            }
                        });
                    ui.add_space(4.0);
                }

                ui.horizontal(|ui| {
                    let undo_text = self
                        .undo
                        .undo_label()
                        .map_or_else(|| "Undo".to_owned(), |l| format!("Undo ({l})"));
                    let redo_text = self
                        .undo
                        .redo_label()
                        .map_or_else(|| "Redo".to_owned(), |l| format!("Redo ({l})"));
                    if ui
                        .add_enabled(
                            !is_read_only && self.undo.can_undo(),
                            egui::Button::new("Undo").small(),
                        )
                        .on_hover_text(undo_text)
                        .clicked()
                    {
                        self.run_undo(actions);
                    }
                    if ui
                        .add_enabled(
                            !is_read_only && self.undo.can_redo(),
                            egui::Button::new("Redo").small(),
                        )
                        .on_hover_text(redo_text)
                        .clicked()
                    {
                        self.run_redo(actions);
                    }
                });
                ui.separator();

                ui.label(RichText::new("Tools (T cycles)").small().strong());
                for tool in MeshEditTool::ALL {
                    let selected = self.tool == tool;
                    if ui.selectable_label(selected, tool.label()).clicked() {
                        self.set_tool(tool);
                    }
                }
                ui.separator();

                match self.tool {
                    MeshEditTool::PullGrid | MeshEditTool::SmoothGrid => {
                        self.render_brush_controls(ui, true);
                        self.render_plateau_clamps(ui);
                    }
                    MeshEditTool::BandGrid => {
                        ui.label(
                            RichText::new(format!(
                                "Selected cells: {}",
                                self.selected_cells.len()
                            ))
                            .small(),
                        );
                        ui.horizontal(|ui| {
                            if ui.small_button("Clear Sel").clicked() {
                                self.selected_cells.clear();
                            }
                            if ui.small_button("Select All").clicked() {
                                self.selected_cells = (0..self.editable.mesh.cells.len()).collect();
                            }
                        });
                        ui.label(
                            RichText::new("Drag box to select; drag selected cell vertically to raise/lower.")
                                .small()
                                .color(Color32::from_rgb(155, 165, 180)),
                        );
                        self.render_plateau_clamps(ui);
                    }
                    MeshEditTool::TerrainType => {
                        self.render_brush_controls(ui, false);
                        ui.add_space(4.0);
                        ui.label(RichText::new("Terrain Type").small().strong());
                        for info in TERRAIN_TYPES {
                            let c = Color32::from_rgb(
                                (info.color[0] * 255.0).round() as u8,
                                (info.color[1] * 255.0).round() as u8,
                                (info.color[2] * 255.0).round() as u8,
                            );
                            let selected = self.brush.target_terrain_type == info.index;
                            ui.horizontal(|ui| {
                                let (swatch, _) =
                                    ui.allocate_exact_size(Vec2::splat(11.0), Sense::hover());
                                ui.painter().rect_filled(swatch, 2.0, c);
                                if ui
                                    .selectable_label(
                                        selected,
                                        RichText::new(format!("{}: {}", info.index, info.name))
                                            .small(),
                                    )
                                    .clicked()
                                {
                                    self.brush.target_terrain_type = info.index;
                                }
                            });
                        }
                    }
                    MeshEditTool::WaterMedia => {
                        self.render_brush_controls(ui, false);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Media Height:").small());
                            let mut h_world = f32::from(self.brush.target_media_height) / 512.0;
                            if ui
                                .add(
                                    egui::DragValue::new(&mut h_world)
                                        .speed(0.05)
                                        .range(-63.0..=63.0),
                                )
                                .changed()
                            {
                                self.brush.target_media_height = (h_world * 512.0)
                                    .round()
                                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                                    as i16;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.water_erase_mode, false, "Paint Media");
                            ui.selectable_value(&mut self.water_erase_mode, true, "Erase Media");
                        });
                    }
                    MeshEditTool::BandMarkers => {
                        ui.label(
                            RichText::new(format!(
                                "Selected markers: {}",
                                self.selected_markers.len()
                            ))
                            .small(),
                        );
                        ui.checkbox(&mut self.marker_place_mode, "Click-Place Mode");
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut self.brush.axis_mode,
                                AxisMode::Local,
                                "Local Axis",
                            );
                            ui.selectable_value(
                                &mut self.brush.axis_mode,
                                AxisMode::World,
                                "World Axis",
                            );
                        });
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(
                                    !is_read_only && !self.selected_markers.is_empty(),
                                    egui::Button::new("Edit Marker...").small(),
                                )
                                .clicked()
                            {
                                actions.push(MeshUiAction::OpenEditMarkerDialog);
                            }
                            if ui
                                .add_enabled(
                                    !is_read_only && !self.selected_markers.is_empty(),
                                    egui::Button::new("Delete").small(),
                                )
                                .clicked()
                            {
                                self.run_delete_selected_markers(actions);
                            }
                            if ui
                                .add_enabled(
                                    !self.selected_markers.is_empty(),
                                    egui::Button::new("Clear Sel").small(),
                                )
                                .clicked()
                            {
                                self.selected_markers.clear();
                            }
                        });
                        if !is_read_only && !self.selected_markers.is_empty() {
                            ui.horizontal(|ui| {
                                if ui.small_button("Yaw -15°").clicked() {
                                    self.rotate_selected_markers_step(-15.0, actions);
                                }
                                if ui.small_button("Yaw +15°").clicked() {
                                    self.rotate_selected_markers_step(15.0, actions);
                                }
                            });
                        }
                        ui.label(
                            RichText::new(
                                "Click/box select; Shift multi; Alt+click team; drag XZ, Shift+drag Z; Ctrl+click place.",
                            )
                            .small()
                            .color(Color32::from_rgb(155, 165, 180)),
                        );
                    }
                }

                ui.separator();
                ui.label(RichText::new("Click Grid").small().strong());
                ui.horizontal_wrapped(|ui| {
                    for target in ClickTarget::ALL {
                        ui.selectable_value(&mut self.brush.click_target, target, target.label());
                    }
                });

                ui.add_space(4.0);
                ui.label(RichText::new("Modify Grids").small().strong());
                ui.checkbox(&mut self.brush.modify.render, "Render Grid");
                ui.checkbox(&mut self.brush.modify.physics, "Physics Grid");
                ui.checkbox(&mut self.brush.modify.media, "Media Grid");
                ui.checkbox(
                    &mut self.brush.modify.markers_with_mesh,
                    "Modify Markers with Mesh",
                );

                ui.separator();
                ui.label(RichText::new("Utilities").small().strong());
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("F1 Ren=Phys").small())
                        .clicked()
                    {
                        self.run_f1_render_eq_physical(actions);
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("F2 Phys=Ren").small())
                        .clicked()
                    {
                        self.run_f2_physical_eq_render(actions);
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("F3 Auto Media").small())
                        .clicked()
                    {
                        self.run_f3_auto_media_terrain(actions);
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("F5 Raise Edges").small())
                        .clicked()
                    {
                        self.run_f5_raise_edges(actions);
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("Clear Pitch/Roll").small())
                        .clicked()
                    {
                        self.run_clear_pitch_roll(actions);
                    }
                });
            });
    }

    fn rotate_selected_markers_step(&mut self, delta_deg: f32, actions: &mut Vec<MeshUiAction>) {
        if let Some(session) = MarkerDragSession::begin(&self.editable, &self.selected_markers) {
            session.apply_rotate_yaw(&mut self.editable, delta_deg);
            let cmd = session.finish(&self.editable, "Rotate Markers");
            if !cmd.is_noop() {
                self.undo.push(cmd);
                actions.push(MeshUiAction::PersistAndSync {
                    scope: MeshSyncScope::MARKERS,
                    status: format!("Rotated selected marker(s) by {delta_deg:+.0}°"),
                });
            }
        }
    }

    fn render_brush_controls(&mut self, ui: &mut egui::Ui, show_softness: bool) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.brush.shape, BrushShape::Round, "Round");
            ui.selectable_value(&mut self.brush.shape, BrushShape::Square, "Square");
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Width (< >):").small());
            ui.add(
                egui::DragValue::new(&mut self.brush.radius)
                    .speed(0.25)
                    .range(0.5..=32.0),
            );
        });
        if show_softness {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Soft ([ ]):").small());
                let mut pct = self.brush.softness * 100.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut pct)
                            .speed(2.0)
                            .range(0.0..=100.0)
                            .suffix("%"),
                    )
                    .changed()
                {
                    self.brush.softness = (pct / 100.0).clamp(0.0, 1.0);
                }
            });
        }
    }

    fn render_plateau_clamps(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.brush.clamp_min_enabled, "Min Y");
            ui.add_enabled(
                self.brush.clamp_min_enabled,
                egui::DragValue::new(&mut self.brush.clamp_min)
                    .speed(0.1)
                    .range(-63.0..=63.0),
            );
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.brush.clamp_max_enabled, "Max Y");
            ui.add_enabled(
                self.brush.clamp_max_enabled,
                egui::DragValue::new(&mut self.brush.clamp_max)
                    .speed(0.1)
                    .range(-63.0..=63.0),
            );
        });
    }

    pub fn render_palette_sidebar(
        &mut self,
        ui: &mut egui::Ui,
        is_read_only: bool,
        tag_name_lookup: impl Fn(FourCC, FourCC) -> Option<String>,
        actions: &mut Vec<MeshUiAction>,
    ) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Marker Palette").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("x").clicked() {
                    self.show_palette_sidebar = false;
                }
            });
        });

        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(self.palette_type_filter.is_none(), "All")
                .clicked()
            {
                self.palette_type_filter = None;
            }
            for &(ty, label, _) in &PALETTE_TYPE_OPTIONS {
                if ui
                    .selectable_label(self.palette_type_filter == Some(ty), label)
                    .clicked()
                {
                    self.palette_type_filter = Some(ty);
                }
            }
        });

        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!is_read_only, egui::Button::new("New").small())
                .clicked()
            {
                actions.push(MeshUiAction::OpenNewPaletteDialog);
            }
            let has_sel = self.selected_palette.is_some();
            if ui
                .add_enabled(!is_read_only && has_sel, egui::Button::new("Edit").small())
                .clicked()
                && let Some(idx) = self.selected_palette
            {
                actions.push(MeshUiAction::OpenEditPaletteDialog(idx));
            }
            if ui
                .add_enabled(
                    !is_read_only && has_sel,
                    egui::Button::new("Delete").small(),
                )
                .clicked()
                && let Some(idx) = self.selected_palette
                && let Some(cmd) = cmd_delete_palette(&mut self.editable, idx)
            {
                self.undo.push(cmd);
                self.clamp_selections();
                actions.push(MeshUiAction::PersistAndSync {
                    scope: MeshSyncScope::MARKERS,
                    status: "Deleted marker palette entry".to_owned(),
                });
            }
            if ui
                .add_enabled(has_sel, egui::Button::new("Select").small())
                .clicked()
                && let Some(idx) = self.selected_palette
            {
                self.selected_markers = select_markers_for_palette(&self.editable, idx);
                self.tool = MeshEditTool::BandMarkers;
                actions.push(MeshUiAction::StatusMessage(format!(
                    "Selected {} marker(s) for palette #{idx}",
                    self.selected_markers.len()
                )));
            }
        });
        ui.separator();

        let counts = palette_marker_counts(&self.editable);
        egui::ScrollArea::vertical()
            .id_salt("marker_palette_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.editable.mesh.palettes.is_empty() {
                    ui.label(
                        RichText::new("No palettes on mesh. Click New to add one.")
                            .small()
                            .color(Color32::from_rgb(145, 154, 170)),
                    );
                    return;
                }
                for (gi, pal) in self.editable.mesh.palettes.iter().enumerate() {
                    if let Some(filter_ty) = self.palette_type_filter
                        && pal.marker_type != filter_ty
                    {
                        continue;
                    }
                    let (vis, inv) = counts.get(gi).copied().unwrap_or((0, 0));
                    let type_label = palette_type_label(pal.marker_type);
                    let tag_desc = palette_type_tag_group(pal.marker_type)
                        .and_then(|grp| tag_name_lookup(grp, pal.tag_id))
                        .unwrap_or_else(|| {
                            if u32::from_be_bytes(pal.tag_id.0) == u32::MAX {
                                "(observer)".to_owned()
                            } else {
                                pal.tag_id.to_string()
                            }
                        });
                    let row = format!(
                        "[{type_label}] {tag_desc}  T:{}  ({vis}/{inv})",
                        pal.team_index()
                    );
                    let selected = self.selected_palette == Some(gi);
                    let resp = ui.selectable_label(selected, RichText::new(row).small());
                    if resp.clicked() {
                        self.selected_palette = Some(gi);
                    }
                    if resp.double_clicked() && !is_read_only {
                        self.selected_palette = Some(gi);
                        actions.push(MeshUiAction::OpenEditPaletteDialog(gi));
                    }
                }
            });
    }

    pub fn render_script_drawer(
        &mut self,
        ui: &mut egui::Ui,
        is_read_only: bool,
        actions: &mut Vec<MeshUiAction>,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Map Actions Script").strong());
            if ui
                .add_enabled(
                    !is_read_only && self.script_error.is_none(),
                    egui::Button::new("Apply to Mesh").small(),
                )
                .clicked()
            {
                match self.apply_script_to_mesh() {
                    Ok(scope) => {
                        actions.push(MeshUiAction::PersistAndSync {
                            scope,
                            status: format!(
                                "Applied {} map action(s) to mesh",
                                self.script_action_count
                            ),
                        });
                    }
                    Err(err) => {
                        actions.push(MeshUiAction::StatusMessage(format!(
                            "Script compile error: {err}"
                        )));
                    }
                }
            }
            if ui.small_button("Reload from Mesh").clicked() {
                self.reload_script_from_mesh();
            }
            if ui
                .add_enabled(
                    !is_read_only,
                    egui::Button::new("Import Map Actions...").small(),
                )
                .clicked()
            {
                actions.push(MeshUiAction::ImportMapActions);
            }
            if ui.small_button("Export Map Actions...").clicked() {
                actions.push(MeshUiAction::ExportMapActions);
            }
            ui.separator();
            if let Some(err) = &self.script_error {
                ui.label(
                    RichText::new(format!("Error: {err}"))
                        .small()
                        .color(Color32::from_rgb(255, 130, 130)),
                );
            } else {
                let dirty_tag = if self.script_dirty {
                    " (unapplied)"
                } else {
                    ""
                };
                ui.label(
                    RichText::new(format!(
                        "Valid: {} action(s){dirty_tag}",
                        self.script_action_count
                    ))
                    .small()
                    .color(Color32::from_rgb(130, 224, 150)),
                );
            }
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("map_actions_script_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let edit = egui::TextEdit::multiline(&mut self.script_text)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(10);
                if ui.add_enabled(!is_read_only, edit).changed() {
                    self.script_dirty = true;
                    self.validate_script();
                }
            });
    }
}
