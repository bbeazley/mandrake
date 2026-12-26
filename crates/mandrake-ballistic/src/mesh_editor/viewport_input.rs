use std::collections::HashSet;

use egui::{PointerButton, Rect};

use crate::camera::EditorCamera;
use crate::colormap_paint::{ColormapBrushMode, PixelRect};
use crate::mesh_edit::{
    BandGridSession, CellPaintStroke, MarkerDragSession, MeshEditTool, PullGridSession,
    SmoothGridSession, cmd_place_marker, select_markers_for_team_group,
};
use crate::overlays::MarkerOverlayInput;
use crate::picking::{
    ClickTarget, cells_in_screen_rect, markers_in_screen_rect, pick_marker, pick_mesh_grid,
    ray_horizontal_plane_xz, ray_vertical_axis_y,
};
use crate::undo::{MeshEditCommand, MeshSyncScope};

use super::{
    ActiveViewportDrag, ColormapAccess, MeshEditorSession, MeshUiAction, merge_pixel_rects,
};

impl MeshEditorSession {
    #[allow(clippy::too_many_arguments)]
    pub fn handle_viewport_input(
        &mut self,
        rect: Rect,
        response: &egui::Response,
        ctx: &egui::Context,
        camera: &EditorCamera,
        markers: &[MarkerOverlayInput],
        is_read_only: bool,
        colormap_access: ColormapAccess,
        actions: &mut Vec<MeshUiAction>,
    ) {
        let viewport_px = [rect.width().max(1.0), rect.height().max(1.0)];
        let effective_click_target = match self.tool {
            MeshEditTool::WaterMedia => ClickTarget::Media,
            MeshEditTool::ColormapPaint => ClickTarget::Render,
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

            if !modifiers.alt && self.map_actions_ui.pending_point_pick.is_some() {
                if is_read_only {
                    self.map_actions_ui.pending_point_pick = None;
                    actions.push(MeshUiAction::ReadOnlyBlocked);
                    return;
                }
                let hit = pick_mesh_grid(
                    &self.editable.mesh,
                    camera,
                    local,
                    viewport_px,
                    ClickTarget::Physics,
                    self.brush.target_media_height,
                )
                .or(self.hover_hit);
                if let Some(hit) = hit {
                    self.apply_picked_map_point(
                        hit.col,
                        hit.row,
                        hit.world_pos[1],
                        modifiers.shift,
                        actions,
                    );
                } else {
                    actions.push(MeshUiAction::StatusMessage(
                        "Click on the mesh terrain to pick a map coordinate".to_owned(),
                    ));
                }
                return;
            }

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
                    MeshEditTool::ColormapPaint
                        if self.colormap_brush.mode == ColormapBrushMode::Eyedropper =>
                    {
                        self.try_sample_colormap_at_hover(actions);
                        return;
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
                MeshEditTool::ColormapPaint => {
                    if self.colormap_brush.mode == ColormapBrushMode::Eyedropper {
                        self.try_sample_colormap_at_hover(actions);
                        return;
                    }
                    if !matches!(colormap_access, ColormapAccess::Editable(_)) {
                        actions.push(MeshUiAction::ReadOnlyBlocked);
                        return;
                    }
                    let cw = self.editable.mesh.cell_width;
                    let ch = self.editable.mesh.cell_height;
                    if let (Some(hit), Some(canvas)) =
                        (self.hover_hit, self.colormap_canvas.as_mut())
                    {
                        canvas.begin_stroke();
                        if let Some(rect) =
                            canvas.apply_dab(hit.col, hit.row, cw, ch, &self.colormap_brush)
                        {
                            actions.push(MeshUiAction::UploadColormapRegion(rect));
                        }
                        self.active_drag = ActiveViewportDrag::ColormapPaint {
                            last_cell: Some((hit.col, hit.row)),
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
                            colormap: false,
                            lightmap: false,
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
                            colormap: false,
                            lightmap: false,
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
                            colormap: false,
                            lightmap: false,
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
                ActiveViewportDrag::ColormapPaint { last_cell } => {
                    let cw = self.editable.mesh.cell_width;
                    let ch = self.editable.mesh.cell_height;
                    if let (Some(hit), Some(canvas)) =
                        (self.hover_hit, self.colormap_canvas.as_mut())
                    {
                        let (prev_col, prev_row) = last_cell.unwrap_or((hit.col, hit.row));
                        let dist = (hit.col - prev_col).hypot(hit.row - prev_row);
                        if last_cell.is_none() || dist >= 0.05 {
                            let px_per_cell =
                                (canvas.width() as f32 / f32::from(cw.max(1))).max(1.0);
                            let radius_cells =
                                (self.colormap_brush.radius_px / px_per_cell).max(0.15);
                            let step = (radius_cells * 0.35).max(0.15);
                            let steps = if dist < 1e-4 {
                                1usize
                            } else {
                                (dist / step).ceil().clamp(1.0, 32.0) as usize
                            };
                            let mut merged_rect: Option<PixelRect> = None;
                            for s in 1..=steps {
                                let t = s as f32 / steps as f32;
                                let c = prev_col + (hit.col - prev_col) * t;
                                let r = prev_row + (hit.row - prev_row) * t;
                                if let Some(rect) =
                                    canvas.apply_dab(c, r, cw, ch, &self.colormap_brush)
                                {
                                    merged_rect = Some(match merged_rect {
                                        Some(prev) => merge_pixel_rects(prev, rect),
                                        None => rect,
                                    });
                                }
                            }
                            *last_cell = Some((hit.col, hit.row));
                            if let Some(rect) = merged_rect {
                                actions.push(MeshUiAction::UploadColormapRegion(rect));
                            }
                        }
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
                            colormap: false,
                            lightmap: false,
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
                            colormap: false,
                            lightmap: false,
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
                            colormap: false,
                            lightmap: false,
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
                ActiveViewportDrag::ColormapPaint { .. } => {
                    if let Some(canvas) = self.colormap_canvas.as_mut() {
                        let patches = canvas.finish_stroke();
                        if !patches.is_empty() {
                            let tile_count = patches.len();
                            let label = format!("Colormap {}", self.colormap_brush.mode.label());
                            self.undo.push(MeshEditCommand::ColormapTiles {
                                label: label.clone(),
                                tiles: patches,
                            });
                            actions.push(MeshUiAction::CommitColormapTiles {
                                status: format!("{label} ({tile_count} tile(s))"),
                            });
                        }
                    }
                }
                ActiveViewportDrag::None => {}
            }
        }
    }

    fn try_sample_colormap_at_hover(&mut self, actions: &mut Vec<MeshUiAction>) {
        if let (Some(hit), Some(canvas)) = (self.hover_hit, self.colormap_canvas.as_ref())
            && let Some(rgb) = canvas.sample_color(
                hit.col,
                hit.row,
                self.editable.mesh.cell_width,
                self.editable.mesh.cell_height,
            )
        {
            self.colormap_brush.color = rgb;
            actions.push(MeshUiAction::StatusMessage(format!(
                "Sampled colormap RGB({}, {}, {})",
                rgb[0], rgb[1], rgb[2]
            )));
        }
    }
}
