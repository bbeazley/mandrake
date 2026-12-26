use crate::mesh_edit::{
    MarkerDragSession, cmd_auto_set_media_terrain_type, cmd_clear_pitch_and_roll,
    cmd_delete_markers, cmd_raise_mesh_edges, cmd_set_physical_to_render,
    cmd_set_render_to_physical,
};
use crate::undo::{MeshEditCommand, MeshSyncScope};

use super::{MeshEditorSession, MeshUiAction};

impl MeshEditorSession {
    pub fn run_undo(&mut self, actions: &mut Vec<MeshUiAction>) {
        if let Some((label, scope, rects)) = self
            .undo
            .undo_with_colormap(&mut self.editable, self.colormap_canvas.as_mut())
        {
            self.clamp_selections();
            if scope.map_actions {
                self.map_actions_ui.bump_revision();
                self.reload_script_from_mesh();
            }
            if scope.colormap {
                actions.push(MeshUiAction::SyncColormapFromUndo {
                    rects,
                    status: format!("Undo: {label}"),
                });
            } else {
                actions.push(MeshUiAction::PersistAndSync {
                    scope,
                    status: format!("Undo: {label}"),
                });
            }
        }
    }

    pub fn run_redo(&mut self, actions: &mut Vec<MeshUiAction>) {
        if let Some((label, scope, rects)) = self
            .undo
            .redo_with_colormap(&mut self.editable, self.colormap_canvas.as_mut())
        {
            self.clamp_selections();
            if scope.map_actions {
                self.map_actions_ui.bump_revision();
                self.reload_script_from_mesh();
            }
            if scope.colormap {
                actions.push(MeshUiAction::SyncColormapFromUndo {
                    rects,
                    status: format!("Redo: {label}"),
                });
            } else {
                actions.push(MeshUiAction::PersistAndSync {
                    scope,
                    status: format!("Redo: {label}"),
                });
            }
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
                    colormap: false,
                    lightmap: false,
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
                    colormap: false,
                    lightmap: false,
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

    pub(super) fn rotate_selected_markers_step(
        &mut self,
        delta_deg: f32,
        actions: &mut Vec<MeshUiAction>,
    ) {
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

    pub(super) fn clamp_selections(&mut self) {
        let max_c = self.editable.mesh.cells.len();
        self.selected_cells.retain(|&i| i < max_c);
        let max_m = self.editable.mesh.markers.len();
        self.selected_markers.retain(|&i| i < max_m);
        if let Some(p) = self.selected_palette
            && p >= self.editable.mesh.palettes.len()
        {
            self.selected_palette = self.editable.mesh.palettes.len().checked_sub(1);
        }
        self.ensure_selected_action_valid();
    }
}
