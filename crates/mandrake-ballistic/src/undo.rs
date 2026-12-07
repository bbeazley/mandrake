use mandrake_tag::m3::{M3EditableMesh, M3MarkerExtra};
use mandrake_tag::map_action::MeshMapActions;
use mandrake_tag::mesh::{MarkerEntry, MarkerPaletteEntry, Myth2Cell};

use crate::colormap_paint::{ColormapCanvas, DirtyTilePatch, PixelRect};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshSyncScope {
    pub terrain: bool,
    pub water: bool,
    pub markers: bool,
    pub map_actions: bool,
    pub colormap: bool,
    pub lightmap: bool,
}

impl MeshSyncScope {
    pub const TERRAIN: Self = Self {
        terrain: true,
        water: false,
        markers: false,
        map_actions: false,
        colormap: false,
        lightmap: false,
    };

    pub const TERRAIN_AND_WATER: Self = Self {
        terrain: true,
        water: true,
        markers: false,
        map_actions: false,
        colormap: false,
        lightmap: false,
    };

    pub const MARKERS: Self = Self {
        terrain: false,
        water: false,
        markers: true,
        map_actions: false,
        colormap: false,
        lightmap: false,
    };

    pub const MAP_ACTIONS: Self = Self {
        terrain: false,
        water: false,
        markers: false,
        map_actions: true,
        colormap: false,
        lightmap: false,
    };

    pub const COLORMAP: Self = Self {
        terrain: false,
        water: false,
        markers: false,
        map_actions: false,
        colormap: true,
        lightmap: false,
    };

    pub const LIGHTMAP: Self = Self {
        terrain: false,
        water: false,
        markers: false,
        map_actions: false,
        colormap: false,
        lightmap: true,
    };

    pub fn any(self) -> bool {
        self.terrain
            || self.water
            || self.markers
            || self.map_actions
            || self.colormap
            || self.lightmap
    }

    pub fn merge(&mut self, other: Self) {
        self.terrain |= other.terrain;
        self.water |= other.water;
        self.markers |= other.markers;
        self.map_actions |= other.map_actions;
        self.colormap |= other.colormap;
        self.lightmap |= other.lightmap;
    }
}

pub type MarkerSnapshot = (MarkerEntry, M3MarkerExtra);

pub fn snapshot_markers(editable: &M3EditableMesh) -> Vec<MarkerSnapshot> {
    editable
        .mesh
        .markers
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let extra = editable.marker_extras.get(i).copied().unwrap_or_default();
            (m.clone(), extra)
        })
        .collect()
}

pub fn restore_markers(editable: &mut M3EditableMesh, snapshot: &[MarkerSnapshot]) {
    editable.mesh.markers = snapshot.iter().map(|(m, _)| m.clone()).collect();
    editable.marker_extras = snapshot.iter().map(|(_, e)| *e).collect();
    editable.mesh.marker_count = editable.mesh.markers.len() as u32;
}

#[derive(Clone, Debug)]
pub enum MeshEditCommand {
    Cells {
        label: String,
        changes: Vec<(usize, Myth2Cell, Myth2Cell)>,
        marker_heights: Vec<(usize, i32, i16, i32, i16)>,
        affects_water: bool,
    },
    Markers {
        label: String,
        before: Vec<MarkerSnapshot>,
        after: Vec<MarkerSnapshot>,
    },
    PalettesAndMarkers {
        label: String,
        before_palettes: Vec<MarkerPaletteEntry>,
        after_palettes: Vec<MarkerPaletteEntry>,
        before_markers: Vec<MarkerSnapshot>,
        after_markers: Vec<MarkerSnapshot>,
    },
    MapActions {
        label: String,
        before: MeshMapActions,
        after: MeshMapActions,
    },
    ColormapTiles {
        label: String,
        tiles: Vec<DirtyTilePatch>,
    },
}

impl MeshEditCommand {
    pub fn label(&self) -> &str {
        match self {
            Self::Cells { label, .. }
            | Self::Markers { label, .. }
            | Self::PalettesAndMarkers { label, .. }
            | Self::MapActions { label, .. }
            | Self::ColormapTiles { label, .. } => label,
        }
    }

    pub fn is_noop(&self) -> bool {
        match self {
            Self::Cells {
                changes,
                marker_heights,
                ..
            } => changes.is_empty() && marker_heights.is_empty(),
            Self::Markers { before, after, .. } => before == after,
            Self::PalettesAndMarkers {
                before_palettes,
                after_palettes,
                before_markers,
                after_markers,
                ..
            } => before_palettes == after_palettes && before_markers == after_markers,
            Self::MapActions { before, after, .. } => before == after,
            Self::ColormapTiles { tiles, .. } => tiles.is_empty(),
        }
    }

    pub fn apply(&self, editable: &mut M3EditableMesh, forward: bool) -> MeshSyncScope {
        self.apply_with_colormap(editable, None, forward).0
    }

    pub fn apply_with_colormap(
        &self,
        editable: &mut M3EditableMesh,
        canvas: Option<&mut ColormapCanvas>,
        forward: bool,
    ) -> (MeshSyncScope, Vec<PixelRect>) {
        match self {
            Self::Cells {
                changes,
                marker_heights,
                affects_water,
                ..
            } => {
                for &(idx, before, after) in changes {
                    if let Some(cell) = editable.mesh.cells.get_mut(idx) {
                        *cell = if forward { after } else { before };
                    }
                }
                if editable.marker_extras.len() < editable.mesh.markers.len() {
                    editable
                        .marker_extras
                        .resize(editable.mesh.markers.len(), M3MarkerExtra::default());
                }
                for &(idx, old_z, old_h, new_z, new_h) in marker_heights {
                    if let Some(m) = editable.mesh.markers.get_mut(idx) {
                        m.z = if forward { new_z } else { old_z };
                    }
                    if let Some(e) = editable.marker_extras.get_mut(idx) {
                        e.height = if forward { new_h } else { old_h };
                    }
                }
                (
                    MeshSyncScope {
                        terrain: !changes.is_empty(),
                        water: *affects_water,
                        markers: !marker_heights.is_empty(),
                        map_actions: false,
                        colormap: false,
                        lightmap: false,
                    },
                    Vec::new(),
                )
            }
            Self::Markers { before, after, .. } => {
                restore_markers(editable, if forward { after } else { before });
                (MeshSyncScope::MARKERS, Vec::new())
            }
            Self::PalettesAndMarkers {
                before_palettes,
                after_palettes,
                before_markers,
                after_markers,
                ..
            } => {
                editable.mesh.palettes = if forward {
                    after_palettes.clone()
                } else {
                    before_palettes.clone()
                };
                editable.mesh.palette_count = editable.mesh.palettes.len() as u32;
                restore_markers(
                    editable,
                    if forward {
                        after_markers
                    } else {
                        before_markers
                    },
                );
                (MeshSyncScope::MARKERS, Vec::new())
            }
            Self::MapActions { before, after, .. } => {
                editable.map_actions = if forward {
                    after.clone()
                } else {
                    before.clone()
                };
                (MeshSyncScope::MAP_ACTIONS, Vec::new())
            }
            Self::ColormapTiles { tiles, .. } => {
                let rects = canvas
                    .map(|c| c.apply_tile_patches(tiles, forward))
                    .unwrap_or_default();
                (MeshSyncScope::COLORMAP, rects)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct MeshUndoStack {
    undo_stack: Vec<MeshEditCommand>,
    redo_stack: Vec<MeshEditCommand>,
    max_depth: usize,
}

impl Default for MeshUndoStack {
    fn default() -> Self {
        Self::new(128)
    }
}

impl MeshUndoStack {
    pub fn new(max_depth: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_depth: max_depth.max(1),
        }
    }

    pub fn push(&mut self, cmd: MeshEditCommand) {
        if cmd.is_noop() {
            return;
        }
        self.redo_stack.clear();
        if self.undo_stack.len() >= self.max_depth {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(cmd);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo_stack.last().map(MeshEditCommand::label)
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo_stack.last().map(MeshEditCommand::label)
    }

    pub fn next_undo_is_colormap(&self) -> bool {
        matches!(
            self.undo_stack.last(),
            Some(MeshEditCommand::ColormapTiles { .. })
        )
    }

    pub fn next_redo_is_colormap(&self) -> bool {
        matches!(
            self.redo_stack.last(),
            Some(MeshEditCommand::ColormapTiles { .. })
        )
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub fn undo(&mut self, editable: &mut M3EditableMesh) -> Option<(String, MeshSyncScope)> {
        let (label, scope, _) = self.undo_with_colormap(editable, None)?;
        Some((label, scope))
    }

    pub fn redo(&mut self, editable: &mut M3EditableMesh) -> Option<(String, MeshSyncScope)> {
        let (label, scope, _) = self.redo_with_colormap(editable, None)?;
        Some((label, scope))
    }

    pub fn undo_with_colormap(
        &mut self,
        editable: &mut M3EditableMesh,
        canvas: Option<&mut ColormapCanvas>,
    ) -> Option<(String, MeshSyncScope, Vec<PixelRect>)> {
        let cmd = self.undo_stack.pop()?;
        let label = cmd.label().to_owned();
        let (scope, rects) = cmd.apply_with_colormap(editable, canvas, false);
        self.redo_stack.push(cmd);
        Some((label, scope, rects))
    }

    pub fn redo_with_colormap(
        &mut self,
        editable: &mut M3EditableMesh,
        canvas: Option<&mut ColormapCanvas>,
    ) -> Option<(String, MeshSyncScope, Vec<PixelRect>)> {
        let cmd = self.redo_stack.pop()?;
        let label = cmd.label().to_owned();
        let (scope, rects) = cmd.apply_with_colormap(editable, canvas, true);
        self.undo_stack.push(cmd);
        Some((label, scope, rects))
    }
}
