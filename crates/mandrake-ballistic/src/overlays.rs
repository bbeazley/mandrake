use bytemuck::{Pod, Zeroable};
use mandrake_m3_render::{M3LocalBounds, m3_cell_render_height};
use mandrake_render::{GrowableGpuBuffer, SCENE_UNIFORMS_WGSL};
use mandrake_tag::m3::{M3_MARKER_TYPE_LOCAL_PROJ_GROUP, M3_MARKER_TYPE_PROJECTILE};
use mandrake_tag::mesh::{MarkerPaletteEntry, MeshTag};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MarkerDisplayMode {
    Hide,
    MarkersOnly,
    BoundingBoxes,
    SimpleModels,
    #[default]
    ComplexModels,
}

impl MarkerDisplayMode {
    pub const ALL: [Self; 5] = [
        Self::Hide,
        Self::MarkersOnly,
        Self::BoundingBoxes,
        Self::SimpleModels,
        Self::ComplexModels,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hide => "Hide Markers",
            Self::MarkersOnly => "Markers Only",
            Self::BoundingBoxes => "Bounding Boxes",
            Self::SimpleModels => "Simple Models",
            Self::ComplexModels => "Complex Models",
        }
    }

    pub const fn shows_models(self) -> bool {
        matches!(self, Self::SimpleModels | Self::ComplexModels)
    }

    pub const fn shows_complex_attachments(self) -> bool {
        matches!(self, Self::ComplexModels)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewportDisplayOptions {
    pub show_colormap: bool,
    pub show_terrain_type: bool,
    pub show_render_grid: bool,
    pub show_physics_grid: bool,
    pub show_media_grid: bool,
    pub show_water: bool,
    pub animate_water: bool,
    pub show_ground_sprites: bool,
    pub marker_mode: MarkerDisplayMode,
}

impl Default for ViewportDisplayOptions {
    fn default() -> Self {
        Self {
            show_colormap: true,
            show_terrain_type: false,
            show_render_grid: false,
            show_physics_grid: false,
            show_media_grid: false,
            show_water: true,
            animate_water: false,
            show_ground_sprites: true,
            marker_mode: MarkerDisplayMode::ComplexModels,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainTypeInfo {
    pub index: u8,
    pub name: &'static str,
    pub color: [f32; 3],
}

pub const TERRAIN_TYPES: [TerrainTypeInfo; 16] = [
    TerrainTypeInfo {
        index: 0,
        name: "Dwarf Media",
        color: [0.25, 0.78, 0.96],
    },
    TerrainTypeInfo {
        index: 1,
        name: "Human Media",
        color: [0.16, 0.54, 0.92],
    },
    TerrainTypeInfo {
        index: 2,
        name: "Giant Media",
        color: [0.10, 0.34, 0.78],
    },
    TerrainTypeInfo {
        index: 3,
        name: "Very Deep Media",
        color: [0.06, 0.16, 0.52],
    },
    TerrainTypeInfo {
        index: 4,
        name: "Sloped",
        color: [0.88, 0.80, 0.30],
    },
    TerrainTypeInfo {
        index: 5,
        name: "Steep",
        color: [0.90, 0.48, 0.16],
    },
    TerrainTypeInfo {
        index: 6,
        name: "Grass",
        color: [0.26, 0.74, 0.28],
    },
    TerrainTypeInfo {
        index: 7,
        name: "Desert",
        color: [0.92, 0.80, 0.50],
    },
    TerrainTypeInfo {
        index: 8,
        name: "Rocky",
        color: [0.60, 0.58, 0.54],
    },
    TerrainTypeInfo {
        index: 9,
        name: "Marsh",
        color: [0.36, 0.56, 0.28],
    },
    TerrainTypeInfo {
        index: 10,
        name: "Snow",
        color: [0.92, 0.96, 1.00],
    },
    TerrainTypeInfo {
        index: 11,
        name: "Forest",
        color: [0.12, 0.44, 0.18],
    },
    TerrainTypeInfo {
        index: 12,
        name: "Special",
        color: [0.54, 0.38, 0.76],
    },
    TerrainTypeInfo {
        index: 13,
        name: "Unused",
        color: [0.42, 0.42, 0.48],
    },
    TerrainTypeInfo {
        index: 14,
        name: "Walking Impassable",
        color: [0.84, 0.22, 0.78],
    },
    TerrainTypeInfo {
        index: 15,
        name: "Flying Impassable",
        color: [0.95, 0.18, 0.22],
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridOverlayKind {
    Render,
    Physics,
    Media,
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct OverlayVertex {
    pub position: [f32; 3],
    pub color: [f32; 4],
}

impl OverlayVertex {
    pub fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![
            0 => Float32x3,
            1 => Float32x4,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRS,
        }
    }
}

pub fn marker_bbox_color(difficulty_flags: i16, invisible: bool) -> [f32; 4] {
    if difficulty_flags <= 1 {
        if invisible {
            [1.0, 0.55, 0.10, 1.0]
        } else {
            [1.0, 0.92, 0.18, 1.0]
        }
    } else if difficulty_flags <= 3 {
        if invisible {
            [0.12, 0.28, 0.66, 1.0]
        } else {
            [0.24, 0.64, 1.0, 1.0]
        }
    } else if invisible {
        [0.62, 0.10, 0.12, 1.0]
    } else {
        [1.0, 0.20, 0.22, 1.0]
    }
}

pub fn marker_gizmo_color(marker_type: i16, difficulty_flags: i16, invisible: bool) -> [f32; 4] {
    match marker_type {
        MarkerPaletteEntry::TYPE_OBSERVER => [0.22, 0.92, 0.96, 1.0],
        MarkerPaletteEntry::TYPE_SOUND => [0.94, 0.34, 0.92, 1.0],
        M3_MARKER_TYPE_PROJECTILE => [1.0, 0.64, 0.16, 1.0],
        M3_MARKER_TYPE_LOCAL_PROJ_GROUP => [1.0, 0.90, 0.28, 1.0],
        _ => marker_bbox_color(difficulty_flags, invisible),
    }
}

pub fn default_marker_local_bounds(marker_type: i16) -> M3LocalBounds {
    let (half_xz, height): (f32, f32) = match marker_type {
        MarkerPaletteEntry::TYPE_UNIT => (0.35, 1.15),
        MarkerPaletteEntry::TYPE_SCENERY => (0.45, 1.25),
        MarkerPaletteEntry::TYPE_OBSERVER => (0.40, 0.80),
        MarkerPaletteEntry::TYPE_SOUND => (0.35, 0.70),
        M3_MARKER_TYPE_PROJECTILE => (0.25, 0.50),
        M3_MARKER_TYPE_LOCAL_PROJ_GROUP => (0.35, 0.70),
        _ => (0.30, 0.65),
    };
    let min = [-half_xz, 0.0, -half_xz];
    let max = [half_xz, height, half_xz];
    let center = [0.0, height * 0.5, 0.0];
    let radius = (half_xz * half_xz * 2.0 + (height * 0.5).powi(2)).sqrt();
    M3LocalBounds {
        min,
        max,
        center,
        radius,
    }
}

fn cell_corner_pos(
    mesh: &MeshTag,
    c: usize,
    r: usize,
    kind: GridOverlayKind,
    y_bias: f32,
) -> [f32; 3] {
    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    let half_w = cw as f32 * 0.5;
    let half_d = ch as f32 * 0.5;
    let cell = mesh
        .cell_at(c.min(cw - 1), r.min(ch - 1))
        .copied()
        .unwrap_or_default();
    let y = match kind {
        GridOverlayKind::Render => m3_cell_render_height(&cell) as f32 / 512.0,
        GridOverlayKind::Physics => f32::from(cell.physical_height) / 512.0,
        GridOverlayKind::Media => f32::from(cell.media_height) / 512.0,
    };
    [half_w - c as f32, y + y_bias, r as f32 - half_d]
}

fn push_line(out: &mut Vec<OverlayVertex>, a: [f32; 3], b: [f32; 3], color: [f32; 4]) {
    out.push(OverlayVertex { position: a, color });
    out.push(OverlayVertex { position: b, color });
}

pub fn build_grid_wireframe_lines(mesh: &MeshTag, kind: GridOverlayKind) -> Vec<OverlayVertex> {
    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    if cw == 0 || ch == 0 || mesh.cells.len() < cw.saturating_mul(ch) {
        return Vec::new();
    }
    let y_bias = match kind {
        GridOverlayKind::Render => 0.024,
        GridOverlayKind::Physics => 0.036,
        GridOverlayKind::Media => 0.048,
    };
    let mut out = Vec::with_capacity(cw * ch * 6);
    for r in 0..ch {
        for c in 0..cw {
            let Some(cell) = mesh.cell_at(c, r) else {
                continue;
            };
            if (cell.flags & 0x4000) != 0 {
                continue;
            }
            let color = match kind {
                GridOverlayKind::Render => [0.88, 0.95, 1.0, 0.80],
                GridOverlayKind::Physics => [0.22, 0.96, 0.34, 0.85],
                GridOverlayKind::Media => {
                    if (cell.flags & 0x1800) != 0 {
                        [0.20, 0.72, 1.0, 0.95]
                    } else {
                        [0.22, 0.44, 0.78, 0.30]
                    }
                }
            };
            let p00 = cell_corner_pos(mesh, c, r, kind, y_bias);
            let p10 = cell_corner_pos(mesh, c + 1, r, kind, y_bias);
            let p01 = cell_corner_pos(mesh, c, r + 1, kind, y_bias);
            let p11 = cell_corner_pos(mesh, c + 1, r + 1, kind, y_bias);

            push_line(&mut out, p00, p10, color);
            push_line(&mut out, p00, p01, color);
            if c + 1 == cw {
                push_line(&mut out, p10, p11, color);
            }
            if r + 1 == ch {
                push_line(&mut out, p01, p11, color);
            }
            if ((c ^ r) & 1) == 0 {
                push_line(&mut out, p00, p11, color);
            } else {
                push_line(&mut out, p10, p01, color);
            }
        }
    }
    out
}

pub fn build_terrain_type_triangles(mesh: &MeshTag) -> Vec<OverlayVertex> {
    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    if cw == 0 || ch == 0 || mesh.cells.len() < cw.saturating_mul(ch) {
        return Vec::new();
    }
    let y_bias = 0.015;
    let alpha = 0.50;
    let mut out = Vec::with_capacity(cw * ch * 6);
    for r in 0..ch {
        for c in 0..cw {
            let Some(cell) = mesh.cell_at(c, r) else {
                continue;
            };
            if (cell.flags & 0x4000) != 0 {
                continue;
            }
            let (hi_type, lo_type) = cell.terrain_types();
            let hi_rgb = TERRAIN_TYPES[usize::from(hi_type) & 0xf].color;
            let lo_rgb = TERRAIN_TYPES[usize::from(lo_type) & 0xf].color;
            let hi_col = [hi_rgb[0], hi_rgb[1], hi_rgb[2], alpha];
            let lo_col = [lo_rgb[0], lo_rgb[1], lo_rgb[2], alpha];

            let p00 = cell_corner_pos(mesh, c, r, GridOverlayKind::Render, y_bias);
            let p10 = cell_corner_pos(mesh, c + 1, r, GridOverlayKind::Render, y_bias);
            let p01 = cell_corner_pos(mesh, c, r + 1, GridOverlayKind::Render, y_bias);
            let p11 = cell_corner_pos(mesh, c + 1, r + 1, GridOverlayKind::Render, y_bias);

            if ((c ^ r) & 1) == 0 {
                out.push(OverlayVertex {
                    position: p00,
                    color: hi_col,
                });
                out.push(OverlayVertex {
                    position: p01,
                    color: hi_col,
                });
                out.push(OverlayVertex {
                    position: p11,
                    color: hi_col,
                });

                out.push(OverlayVertex {
                    position: p00,
                    color: lo_col,
                });
                out.push(OverlayVertex {
                    position: p11,
                    color: lo_col,
                });
                out.push(OverlayVertex {
                    position: p10,
                    color: lo_col,
                });
            } else {
                out.push(OverlayVertex {
                    position: p00,
                    color: hi_col,
                });
                out.push(OverlayVertex {
                    position: p01,
                    color: hi_col,
                });
                out.push(OverlayVertex {
                    position: p10,
                    color: hi_col,
                });

                out.push(OverlayVertex {
                    position: p10,
                    color: lo_col,
                });
                out.push(OverlayVertex {
                    position: p01,
                    color: lo_col,
                });
                out.push(OverlayVertex {
                    position: p11,
                    color: lo_col,
                });
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug)]
pub struct MarkerOverlayInput {
    pub marker_type: i16,
    pub difficulty_flags: i16,
    pub invisible: bool,
    pub world_pos: [f32; 3],
    pub model_matrix: [[f32; 4]; 4],
    pub local_bounds: Option<M3LocalBounds>,
    pub has_model: bool,
}

fn transform_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

fn push_oriented_box(
    out: &mut Vec<OverlayVertex>,
    m: &[[f32; 4]; 4],
    min: [f32; 3],
    max: [f32; 3],
    color: [f32; 4],
) {
    let corners = [
        transform_point(m, [min[0], min[1], min[2]]),
        transform_point(m, [max[0], min[1], min[2]]),
        transform_point(m, [max[0], min[1], max[2]]),
        transform_point(m, [min[0], min[1], max[2]]),
        transform_point(m, [min[0], max[1], min[2]]),
        transform_point(m, [max[0], max[1], min[2]]),
        transform_point(m, [max[0], max[1], max[2]]),
        transform_point(m, [min[0], max[1], max[2]]),
    ];
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (a, b) in EDGES {
        push_line(out, corners[a], corners[b], color);
    }
    let mid_y = (min[1] + max[1]) * 0.5;
    let center = transform_point(m, [(min[0] + max[0]) * 0.5, mid_y, (min[2] + max[2]) * 0.5]);
    let nose = transform_point(
        m,
        [
            (min[0] + max[0]) * 0.5,
            mid_y,
            max[2] + (max[2] - min[2]).max(0.4) * 0.45,
        ],
    );
    push_line(out, center, nose, color);
}

fn push_marker_pin(out: &mut Vec<OverlayVertex>, m: &[[f32; 4]; 4], color: [f32; 4]) {
    let base = transform_point(m, [0.0, 0.03, 0.0]);
    let top = transform_point(m, [0.0, 0.85, 0.0]);
    let mid = transform_point(m, [0.0, 0.45, 0.0]);
    let r = 0.28;
    let px = transform_point(m, [r, 0.45, 0.0]);
    let nx = transform_point(m, [-r, 0.45, 0.0]);
    let pz = transform_point(m, [0.0, 0.45, r]);
    let nz = transform_point(m, [0.0, 0.45, -r]);
    let tip = transform_point(m, [0.0, 0.45, 0.65]);

    push_line(out, base, top, color);
    push_line(out, px, pz, color);
    push_line(out, pz, nx, color);
    push_line(out, nx, nz, color);
    push_line(out, nz, px, color);
    push_line(out, top, px, color);
    push_line(out, top, nx, color);
    push_line(out, top, pz, color);
    push_line(out, top, nz, color);
    push_line(out, mid, tip, color);
}

fn push_helper_gizmo(out: &mut Vec<OverlayVertex>, marker: &MarkerOverlayInput, color: [f32; 4]) {
    let m = &marker.model_matrix;
    match marker.marker_type {
        MarkerPaletteEntry::TYPE_OBSERVER => {
            let eye = transform_point(m, [0.0, 0.55, 0.0]);
            let f0 = transform_point(m, [-0.45, 0.25, 0.95]);
            let f1 = transform_point(m, [0.45, 0.25, 0.95]);
            let f2 = transform_point(m, [0.45, 0.85, 0.95]);
            let f3 = transform_point(m, [-0.45, 0.85, 0.95]);
            for p in [f0, f1, f2, f3] {
                push_line(out, eye, p, color);
            }
            push_line(out, f0, f1, color);
            push_line(out, f1, f2, color);
            push_line(out, f2, f3, color);
            push_line(out, f3, f0, color);
            let stem = transform_point(m, [0.0, 0.02, 0.0]);
            push_line(out, stem, eye, color);
        }
        MarkerPaletteEntry::TYPE_SOUND => {
            let c = transform_point(m, [0.0, 0.50, 0.0]);
            for r in [0.22f32, 0.42f32] {
                let xp = transform_point(m, [r, 0.50, 0.0]);
                let xn = transform_point(m, [-r, 0.50, 0.0]);
                let yp = transform_point(m, [0.0, 0.50 + r, 0.0]);
                let yn = transform_point(m, [0.0, 0.50 - r, 0.0]);
                let zp = transform_point(m, [0.0, 0.50, r]);
                let zn = transform_point(m, [0.0, 0.50, -r]);
                for (a, b) in [
                    (xp, zp),
                    (zp, xn),
                    (xn, zn),
                    (zn, xp),
                    (yp, xp),
                    (yp, xn),
                    (yp, zp),
                    (yp, zn),
                    (yn, xp),
                    (yn, xn),
                    (yn, zp),
                    (yn, zn),
                ] {
                    push_line(out, a, b, color);
                }
            }
            push_line(out, transform_point(m, [0.0, 0.02, 0.0]), c, color);
        }
        M3_MARKER_TYPE_PROJECTILE => {
            let tail = transform_point(m, [0.0, 0.35, -0.35]);
            let tip = transform_point(m, [0.0, 0.35, 0.55]);
            let fl = transform_point(m, [-0.22, 0.35, 0.15]);
            let fr = transform_point(m, [0.22, 0.35, 0.15]);
            let fu = transform_point(m, [0.0, 0.57, 0.15]);
            let fd = transform_point(m, [0.0, 0.13, 0.15]);
            push_line(out, tail, tip, color);
            for f in [fl, fr, fu, fd] {
                push_line(out, tip, f, color);
            }
            push_line(
                out,
                transform_point(m, [0.0, 0.02, 0.0]),
                transform_point(m, [0.0, 0.35, 0.0]),
                color,
            );
        }
        M3_MARKER_TYPE_LOCAL_PROJ_GROUP => {
            let center = transform_point(m, [0.0, 0.45, 0.0]);
            let dirs = [
                [0.45, 0.0, 0.0],
                [-0.45, 0.0, 0.0],
                [0.0, 0.45, 0.0],
                [0.0, -0.40, 0.0],
                [0.0, 0.0, 0.45],
                [0.0, 0.0, -0.45],
                [0.32, 0.32, 0.32],
                [-0.32, 0.32, -0.32],
                [-0.32, 0.32, 0.32],
                [0.32, 0.32, -0.32],
            ];
            for d in dirs {
                let p = transform_point(m, [d[0], 0.45 + d[1], d[2]]);
                push_line(out, center, p, color);
            }
        }
        _ => {
            let bounds = marker
                .local_bounds
                .unwrap_or_else(|| default_marker_local_bounds(marker.marker_type));
            push_oriented_box(out, m, bounds.min, bounds.max, color);
        }
    }
}

pub fn build_marker_overlay_lines(
    markers: &[MarkerOverlayInput],
    mode: MarkerDisplayMode,
) -> Vec<OverlayVertex> {
    if mode == MarkerDisplayMode::Hide || markers.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for marker in markers {
        match mode {
            MarkerDisplayMode::Hide => {}
            MarkerDisplayMode::MarkersOnly => {
                let color = marker_gizmo_color(
                    marker.marker_type,
                    marker.difficulty_flags,
                    marker.invisible,
                );
                push_marker_pin(&mut out, &marker.model_matrix, color);
            }
            MarkerDisplayMode::BoundingBoxes => {
                let color = marker_bbox_color(marker.difficulty_flags, marker.invisible);
                let bounds = marker
                    .local_bounds
                    .unwrap_or_else(|| default_marker_local_bounds(marker.marker_type));
                push_oriented_box(
                    &mut out,
                    &marker.model_matrix,
                    bounds.min,
                    bounds.max,
                    color,
                );
            }
            MarkerDisplayMode::SimpleModels | MarkerDisplayMode::ComplexModels => {
                if !marker.has_model {
                    let color = marker_gizmo_color(
                        marker.marker_type,
                        marker.difficulty_flags,
                        marker.invisible,
                    );
                    push_helper_gizmo(&mut out, marker, color);
                }
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushCursorOverlay {
    pub center_col: f32,
    pub center_row: f32,
    pub radius: f32,
    pub softness: f32,
    pub shape: crate::mesh_edit::BrushShape,
    pub grid_kind: GridOverlayKind,
    pub default_media_height: i16,
    pub color: [f32; 4],
}

fn sample_grid_height(
    mesh: &MeshTag,
    col: f32,
    row: f32,
    kind: GridOverlayKind,
    default_media_height: i16,
) -> f32 {
    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    if cw == 0 || ch == 0 {
        return 0.0;
    }
    let col = col.clamp(0.0, (cw - 1) as f32);
    let row = row.clamp(0.0, (ch - 1) as f32);
    let c0 = col.floor() as usize;
    let r0 = row.floor() as usize;
    let c1 = (c0 + 1).min(cw - 1);
    let r1 = (r0 + 1).min(ch - 1);
    let fc = col - c0 as f32;
    let fr = row - r0 as f32;
    let h = |c: usize, r: usize| -> f32 {
        let cell = mesh.cell_at(c, r).copied().unwrap_or_default();
        match kind {
            GridOverlayKind::Render => m3_cell_render_height(&cell) as f32 / 512.0,
            GridOverlayKind::Physics => f32::from(cell.physical_height) / 512.0,
            GridOverlayKind::Media => {
                if (cell.flags & 0x0100) != 0 {
                    f32::from(cell.media_height) / 512.0
                } else {
                    f32::from(default_media_height) / 512.0
                }
            }
        }
    };
    let h00 = h(c0, r0);
    let h10 = h(c1, r0);
    let h01 = h(c0, r1);
    let h11 = h(c1, r1);
    let top = h00 + fc * (h10 - h00);
    let bot = h01 + fc * (h11 - h01);
    top + fr * (bot - top)
}

fn brush_world_point(
    mesh: &MeshTag,
    col: f32,
    row: f32,
    kind: GridOverlayKind,
    default_media_height: i16,
    y_bias: f32,
) -> [f32; 3] {
    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;
    let y = sample_grid_height(mesh, col, row, kind, default_media_height);
    [half_w - col, y + y_bias, row - half_d]
}

fn push_brush_ring(
    out: &mut Vec<OverlayVertex>,
    mesh: &MeshTag,
    cursor: &BrushCursorOverlay,
    radius: f32,
    color: [f32; 4],
    y_bias: f32,
) {
    if radius <= 1e-3 {
        return;
    }
    match cursor.shape {
        crate::mesh_edit::BrushShape::Round => {
            const SEGS: usize = 64;
            for i in 0..SEGS {
                let a0 = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
                let a1 = ((i + 1) as f32 / SEGS as f32) * std::f32::consts::TAU;
                let p0 = brush_world_point(
                    mesh,
                    cursor.center_col + a0.cos() * radius,
                    cursor.center_row + a0.sin() * radius,
                    cursor.grid_kind,
                    cursor.default_media_height,
                    y_bias,
                );
                let p1 = brush_world_point(
                    mesh,
                    cursor.center_col + a1.cos() * radius,
                    cursor.center_row + a1.sin() * radius,
                    cursor.grid_kind,
                    cursor.default_media_height,
                    y_bias,
                );
                push_line(out, p0, p1, color);
            }
        }
        crate::mesh_edit::BrushShape::Square => {
            const SUB: usize = 16;
            let corners = [
                (cursor.center_col - radius, cursor.center_row - radius),
                (cursor.center_col + radius, cursor.center_row - radius),
                (cursor.center_col + radius, cursor.center_row + radius),
                (cursor.center_col - radius, cursor.center_row + radius),
            ];
            for edge in 0..4 {
                let (c0, r0) = corners[edge];
                let (c1, r1) = corners[(edge + 1) % 4];
                for s in 0..SUB {
                    let t0 = s as f32 / SUB as f32;
                    let t1 = (s + 1) as f32 / SUB as f32;
                    let p0 = brush_world_point(
                        mesh,
                        c0 + (c1 - c0) * t0,
                        r0 + (r1 - r0) * t0,
                        cursor.grid_kind,
                        cursor.default_media_height,
                        y_bias,
                    );
                    let p1 = brush_world_point(
                        mesh,
                        c0 + (c1 - c0) * t1,
                        r0 + (r1 - r0) * t1,
                        cursor.grid_kind,
                        cursor.default_media_height,
                        y_bias,
                    );
                    push_line(out, p0, p1, color);
                }
            }
        }
    }
}

pub fn build_brush_cursor_lines(mesh: &MeshTag, cursor: &BrushCursorOverlay) -> Vec<OverlayVertex> {
    let mut out = Vec::new();
    let y_bias = 0.08;
    push_brush_ring(
        out.as_mut(),
        mesh,
        cursor,
        cursor.radius,
        cursor.color,
        y_bias,
    );

    let inner_r = cursor.radius * (1.0 - cursor.softness.clamp(0.0, 1.0));
    if inner_r > 0.08 && inner_r < cursor.radius - 0.05 {
        let inner_color = [
            cursor.color[0] * 0.85,
            cursor.color[1] * 0.85,
            cursor.color[2] * 0.85,
            cursor.color[3] * 0.55,
        ];
        push_brush_ring(out.as_mut(), mesh, cursor, inner_r, inner_color, y_bias);
    }

    let cross = (cursor.radius * 0.14).clamp(0.15, 0.65);
    let cx0 = brush_world_point(
        mesh,
        cursor.center_col - cross,
        cursor.center_row,
        cursor.grid_kind,
        cursor.default_media_height,
        y_bias + 0.01,
    );
    let cx1 = brush_world_point(
        mesh,
        cursor.center_col + cross,
        cursor.center_row,
        cursor.grid_kind,
        cursor.default_media_height,
        y_bias + 0.01,
    );
    let cz0 = brush_world_point(
        mesh,
        cursor.center_col,
        cursor.center_row - cross,
        cursor.grid_kind,
        cursor.default_media_height,
        y_bias + 0.01,
    );
    let cz1 = brush_world_point(
        mesh,
        cursor.center_col,
        cursor.center_row + cross,
        cursor.grid_kind,
        cursor.default_media_height,
        y_bias + 0.01,
    );
    push_line(&mut out, cx0, cx1, [1.0, 1.0, 1.0, 0.95]);
    push_line(&mut out, cz0, cz1, [1.0, 1.0, 1.0, 0.95]);
    out
}

pub fn build_selected_cells_overlay(
    mesh: &MeshTag,
    selected_cells: &std::collections::HashSet<usize>,
    kind: GridOverlayKind,
) -> (Vec<OverlayVertex>, Vec<OverlayVertex>) {
    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    if cw == 0 || ch == 0 || selected_cells.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let tri_color = [1.0, 0.88, 0.16, 0.28];
    let line_color = [1.0, 0.95, 0.25, 0.95];
    let mut tris = Vec::with_capacity(selected_cells.len() * 6);
    let mut lines = Vec::with_capacity(selected_cells.len() * 8);

    for &idx in selected_cells {
        if idx >= cw * ch {
            continue;
        }
        let c = idx % cw;
        let r = idx / cw;
        let p00 = cell_corner_pos(mesh, c, r, kind, 0.055);
        let p10 = cell_corner_pos(mesh, c + 1, r, kind, 0.055);
        let p01 = cell_corner_pos(mesh, c, r + 1, kind, 0.055);
        let p11 = cell_corner_pos(mesh, c + 1, r + 1, kind, 0.055);

        tris.push(OverlayVertex {
            position: p00,
            color: tri_color,
        });
        tris.push(OverlayVertex {
            position: p01,
            color: tri_color,
        });
        tris.push(OverlayVertex {
            position: p11,
            color: tri_color,
        });
        tris.push(OverlayVertex {
            position: p00,
            color: tri_color,
        });
        tris.push(OverlayVertex {
            position: p11,
            color: tri_color,
        });
        tris.push(OverlayVertex {
            position: p10,
            color: tri_color,
        });

        let l00 = cell_corner_pos(mesh, c, r, kind, 0.070);
        let l10 = cell_corner_pos(mesh, c + 1, r, kind, 0.070);
        let l01 = cell_corner_pos(mesh, c, r + 1, kind, 0.070);
        let l11 = cell_corner_pos(mesh, c + 1, r + 1, kind, 0.070);
        push_line(&mut lines, l00, l10, line_color);
        push_line(&mut lines, l10, l11, line_color);
        push_line(&mut lines, l11, l01, line_color);
        push_line(&mut lines, l01, l00, line_color);
    }

    (tris, lines)
}

pub fn build_selected_markers_overlay(
    markers: &[MarkerOverlayInput],
    selected_markers: &std::collections::HashSet<usize>,
    axis_mode: crate::mesh_edit::AxisMode,
) -> Vec<OverlayVertex> {
    if selected_markers.is_empty() {
        return Vec::new();
    }
    let highlight = [1.0, 0.96, 0.25, 1.0];
    let mut out = Vec::new();
    for &idx in selected_markers {
        let Some(marker) = markers.get(idx) else {
            continue;
        };
        let bounds = marker
            .local_bounds
            .unwrap_or_else(|| default_marker_local_bounds(marker.marker_type));
        let pad = 0.08;
        let min = [
            bounds.min[0] - pad,
            bounds.min[1] - pad * 0.5,
            bounds.min[2] - pad,
        ];
        let max = [
            bounds.max[0] + pad,
            bounds.max[1] + pad,
            bounds.max[2] + pad,
        ];
        push_oriented_box(&mut out, &marker.model_matrix, min, max, highlight);

        let origin = [
            marker.world_pos[0],
            marker.world_pos[1] + 0.06,
            marker.world_pos[2],
        ];
        let axis_len = 1.05;
        let (ax, ay, az) = match axis_mode {
            crate::mesh_edit::AxisMode::World => (
                [origin[0] + axis_len, origin[1], origin[2]],
                [origin[0], origin[1] + axis_len, origin[2]],
                [origin[0], origin[1], origin[2] + axis_len],
            ),
            crate::mesh_edit::AxisMode::Local => {
                let m = &marker.model_matrix;
                let norm_col = |col: usize| -> [f32; 3] {
                    let v = [m[col][0], m[col][1], m[col][2]];
                    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-5);
                    [
                        origin[0] + v[0] / len * axis_len,
                        origin[1] + v[1] / len * axis_len,
                        origin[2] + v[2] / len * axis_len,
                    ]
                };
                (norm_col(0), norm_col(1), norm_col(2))
            }
        };
        push_line(&mut out, origin, ax, [1.0, 0.25, 0.25, 1.0]);
        push_line(&mut out, origin, ay, [0.25, 1.0, 0.35, 1.0]);
        push_line(&mut out, origin, az, [0.25, 0.60, 1.0, 1.0]);
    }
    out
}

const OVERLAY_SHADER_BODY: &str = r#"
struct OverlayVertIn {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
};

struct OverlayVertOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(in: OverlayVertIn) -> OverlayVertOut {
    var out: OverlayVertOut;
    out.clip_position = scene.view_proj * vec4<f32>(in.position, 1.0);
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: OverlayVertOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

pub struct OverlayMeshBuffer {
    gpu: GrowableGpuBuffer<OverlayVertex>,
}

impl OverlayMeshBuffer {
    pub fn new(device: &wgpu::Device, label: &'static str) -> Self {
        Self {
            gpu: GrowableGpuBuffer::with_capacity(device, 1, 64, wgpu::BufferUsages::VERTEX, label),
        }
    }

    pub fn from_vertices(
        device: &wgpu::Device,
        vertices: &[OverlayVertex],
        label: &'static str,
    ) -> Self {
        Self {
            gpu: GrowableGpuBuffer::from_slice(
                device,
                vertices,
                64,
                wgpu::BufferUsages::VERTEX,
                label,
            ),
        }
    }

    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: &[OverlayVertex],
    ) {
        self.gpu.upload(device, queue, vertices);
    }

    pub fn vertex_count(&self) -> u32 {
        self.gpu.len()
    }

    pub fn is_empty(&self) -> bool {
        self.gpu.is_empty()
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        self.gpu.buffer().expect("initial overlay mesh buffer")
    }
}

pub struct OverlayGpuRenderer {
    tri_pipeline: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,
}

impl OverlayGpuRenderer {
    pub fn shader_src() -> String {
        format!("{SCENE_UNIFORMS_WGSL}{OVERLAY_SHADER_BODY}")
    }

    pub fn new(
        device: &wgpu::Device,
        scene_bind_group_layout: &wgpu::BindGroupLayout,
        target_format: wgpu::TextureFormat,
        depth_format: Option<wgpu::TextureFormat>,
    ) -> Self {
        let shader_src = Self::shader_src();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Ballistic Overlay Shader"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Ballistic Overlay Pipeline Layout"),
            bind_group_layouts: &[Some(scene_bind_group_layout)],
            immediate_size: 0,
        });

        let make_pipeline = |label: &str, topology: wgpu::PrimitiveTopology| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(OverlayVertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: depth_format.map(|format| wgpu::DepthStencilState {
                    format,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: if topology == wgpu::PrimitiveTopology::TriangleList {
                        wgpu::DepthBiasState {
                            constant: -2,
                            slope_scale: -1.0,
                            clamp: 0.0,
                        }
                    } else {
                        wgpu::DepthBiasState::default()
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let tri_pipeline = make_pipeline(
            "Ballistic Overlay Triangle Pipeline",
            wgpu::PrimitiveTopology::TriangleList,
        );
        let line_pipeline = make_pipeline(
            "Ballistic Overlay Line Pipeline",
            wgpu::PrimitiveTopology::LineList,
        );

        Self {
            tri_pipeline,
            line_pipeline,
        }
    }

    pub fn draw_triangles<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        mesh: &'a OverlayMeshBuffer,
    ) {
        if mesh.is_empty() {
            return;
        }
        pass.set_pipeline(&self.tri_pipeline);
        pass.set_bind_group(0, scene_bind_group, &[]);
        pass.set_vertex_buffer(0, mesh.buffer().slice(..));
        pass.draw(0..mesh.vertex_count(), 0..1);
    }

    pub fn draw_lines<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        mesh: &'a OverlayMeshBuffer,
    ) {
        if mesh.is_empty() {
            return;
        }
        pass.set_pipeline(&self.line_pipeline);
        pass.set_bind_group(0, scene_bind_group, &[]);
        pass.set_vertex_buffer(0, mesh.buffer().slice(..));
        pass.draw(0..mesh.vertex_count(), 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_tag::m3::M3EditableMesh;
    use mandrake_view::m3::m3_model_matrix;

    #[test]
    fn marker_bbox_colors_match_difficulty_and_visibility_rules() {
        let weak_vis = marker_bbox_color(0, false);
        let weak_inv = marker_bbox_color(1, true);
        let mighty_vis = marker_bbox_color(2, false);
        let mighty_inv = marker_bbox_color(3, true);
        let leg_vis = marker_bbox_color(4, false);
        let leg_inv = marker_bbox_color(4, true);

        // Weak: yellow (visible) vs orange (invisible).
        assert!(weak_vis[0] > 0.9 && weak_vis[1] > 0.85 && weak_vis[2] < 0.3);
        assert!(weak_inv[0] > 0.9 && weak_inv[1] > 0.45 && weak_inv[1] < 0.65 && weak_inv[2] < 0.2);

        // Mighty: blue (visible) vs dark blue (invisible).
        assert!(mighty_vis[2] > 0.9 && mighty_vis[1] > 0.5 && mighty_vis[0] < 0.35);
        assert!(mighty_inv[2] > 0.5 && mighty_inv[2] < mighty_vis[2] && mighty_inv[1] < 0.35);

        // Legendary: red (visible) vs dark red (invisible).
        assert!(leg_vis[0] > 0.9 && leg_vis[1] < 0.3 && leg_vis[2] < 0.3);
        assert!(leg_inv[0] > 0.5 && leg_inv[0] < leg_vis[0] && leg_inv[1] < 0.2);
    }

    #[test]
    fn grid_wireframe_uses_render_physics_and_media_heights() {
        let mut editable = M3EditableMesh::new_flat(1, 1).expect("flat 1x1 mesh");
        editable.mesh.cells[0].physical_height = 512;
        editable.mesh.cells[0].model_index = 255;
        editable.mesh.cells[0].media_height = 1024;
        editable.mesh.cells[0].flags = 0x1800 | 0x67;

        let render_lines = build_grid_wireframe_lines(&editable.mesh, GridOverlayKind::Render);
        let physics_lines = build_grid_wireframe_lines(&editable.mesh, GridOverlayKind::Physics);
        let media_lines = build_grid_wireframe_lines(&editable.mesh, GridOverlayKind::Media);

        assert!(!render_lines.is_empty());
        assert_eq!(render_lines.len() % 2, 0);
        assert_eq!(render_lines.len(), physics_lines.len());
        assert_eq!(render_lines.len(), media_lines.len());

        // Render height = 512 + 255 + 1 = 768 -> 1.5; Physical = 1.0; Media = 2.0.
        assert!((render_lines[0].position[1] - (1.5 + 0.024)).abs() < 1e-4);
        assert!((physics_lines[0].position[1] - (1.0 + 0.036)).abs() < 1e-4);
        assert!((media_lines[0].position[1] - (2.0 + 0.048)).abs() < 1e-4);
        assert!(media_lines[0].color[3] > 0.85, "media cell must be bright");
    }

    #[test]
    fn terrain_type_triangles_emit_two_colored_triangles_per_non_void_cell() {
        let mut editable = M3EditableMesh::new_flat(1, 1).expect("flat 1x1 mesh");
        editable.mesh.cells[0].flags = (13 << 4) | 6;
        editable.mesh.cells[1].flags = 0x4000;

        let tris = build_terrain_type_triangles(&editable.mesh);
        let expected_cells = 32 * 32 - 1;
        assert_eq!(tris.len(), expected_cells * 6);

        let hi_expected = TERRAIN_TYPES[13].color;
        let lo_expected = TERRAIN_TYPES[6].color;
        assert_eq!(tris[0].color[0..3], hi_expected);
        assert_eq!(tris[3].color[0..3], lo_expected);
    }

    #[test]
    fn marker_overlay_modes_generate_expected_geometry() {
        let markers = [
            MarkerOverlayInput {
                marker_type: MarkerPaletteEntry::TYPE_UNIT,
                difficulty_flags: 0,
                invisible: false,
                world_pos: [0.0, 0.0, 0.0],
                model_matrix: m3_model_matrix([0.0, 0.0, 0.0], 0, 1.0),
                local_bounds: None,
                has_model: true,
            },
            MarkerOverlayInput {
                marker_type: MarkerPaletteEntry::TYPE_SOUND,
                difficulty_flags: 4,
                invisible: true,
                world_pos: [2.0, 0.0, 2.0],
                model_matrix: m3_model_matrix([2.0, 0.0, 2.0], 0, 1.0),
                local_bounds: None,
                has_model: false,
            },
        ];

        assert!(build_marker_overlay_lines(&markers, MarkerDisplayMode::Hide).is_empty());

        let pins = build_marker_overlay_lines(&markers, MarkerDisplayMode::MarkersOnly);
        assert_eq!(pins.len(), 2 * 10 * 2);

        let boxes = build_marker_overlay_lines(&markers, MarkerDisplayMode::BoundingBoxes);
        assert_eq!(boxes.len(), 2 * 13 * 2);
        assert_eq!(boxes[0].color, marker_bbox_color(0, false));
        assert_eq!(boxes[26].color, marker_bbox_color(4, true));

        let gizmos = build_marker_overlay_lines(&markers, MarkerDisplayMode::ComplexModels);
        assert!(
            !gizmos.is_empty(),
            "sound marker without model must emit fallback gizmo lines"
        );
        assert_eq!(gizmos.len() % 2, 0);
    }
}
