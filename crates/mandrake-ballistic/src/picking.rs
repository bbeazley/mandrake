use mandrake_m3_render::m3_cell_render_height;
use mandrake_tag::mesh::MeshTag;

use crate::camera::EditorCamera;
use crate::overlays::{GridOverlayKind, MarkerOverlayInput, default_marker_local_bounds};

pub const MESH_FLAG_VERTEX_IS_MEDIA: u16 = 0x0100;
pub const MESH_FLAG_TRI0_IS_MEDIA: u16 = 0x0800;
pub const MESH_FLAG_TRI1_IS_MEDIA: u16 = 0x1000;
pub const MESH_FLAG_CELL_IS_MEDIA: u16 = MESH_FLAG_TRI0_IS_MEDIA | MESH_FLAG_TRI1_IS_MEDIA;
pub const MESH_FLAG_CELL_VOID: u16 = 0x4000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClickTarget {
    #[default]
    Render,
    Physics,
    Media,
    None,
}

impl ClickTarget {
    pub const ALL: [Self; 4] = [Self::Render, Self::Physics, Self::Media, Self::None];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Render => "Render",
            Self::Physics => "Physics",
            Self::Media => "Media",
            Self::None => "None",
        }
    }

    pub const fn to_grid_overlay_kind(self) -> GridOverlayKind {
        match self {
            Self::Render | Self::None => GridOverlayKind::Render,
            Self::Physics => GridOverlayKind::Physics,
            Self::Media => GridOverlayKind::Media,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshPickHit {
    pub world_pos: [f32; 3],
    pub col: f32,
    pub row: f32,
    pub cell_c: usize,
    pub cell_r: usize,
    pub tri_is_low_nibble: bool,
    pub distance: f32,
}

pub fn cell_vertex_height_world(
    mesh: &MeshTag,
    c: usize,
    r: usize,
    target: ClickTarget,
    default_media_height: i16,
) -> f32 {
    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    if cw == 0 || ch == 0 {
        return 0.0;
    }
    let cell = mesh
        .cell_at(c.min(cw - 1), r.min(ch - 1))
        .copied()
        .unwrap_or_default();
    match target {
        ClickTarget::Render | ClickTarget::None => m3_cell_render_height(&cell) as f32 / 512.0,
        ClickTarget::Physics => f32::from(cell.physical_height) / 512.0,
        ClickTarget::Media => {
            if (cell.flags & MESH_FLAG_VERTEX_IS_MEDIA) != 0 {
                f32::from(cell.media_height) / 512.0
            } else {
                f32::from(default_media_height) / 512.0
            }
        }
    }
}

pub fn cell_corner_world(
    mesh: &MeshTag,
    c: usize,
    r: usize,
    target: ClickTarget,
    default_media_height: i16,
) -> [f32; 3] {
    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;
    let y = cell_vertex_height_world(mesh, c, r, target, default_media_height);
    [half_w - c as f32, y, r as f32 - half_d]
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn ray_triangle_intersect(
    origin: [f32; 3],
    dir: [f32; 3],
    v0: [f32; 3],
    v1: [f32; 3],
    v2: [f32; 3],
) -> Option<f32> {
    let e1 = sub3(v1, v0);
    let e2 = sub3(v2, v0);
    let p = cross3(dir, e2);
    let det = dot3(e1, p);
    if det.abs() < 1e-7 {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = sub3(origin, v0);
    let u = dot3(tvec, p) * inv_det;
    if !(-1e-4..=1.0 + 1e-4).contains(&u) {
        return None;
    }
    let q = cross3(tvec, e1);
    let v = dot3(dir, q) * inv_det;
    if v < -1e-4 || u + v > 1.0 + 1e-4 {
        return None;
    }
    let t = dot3(e2, q) * inv_det;
    if t > 1e-4 { Some(t) } else { None }
}

fn ray_aabb_intersect(
    origin: [f32; 3],
    dir: [f32; 3],
    min: [f32; 3],
    max: [f32; 3],
) -> Option<(f32, f32)> {
    let mut tmin = 0.0f32;
    let mut tmax = f32::INFINITY;
    for axis in 0..3 {
        if dir[axis].abs() < 1e-8 {
            if origin[axis] < min[axis] || origin[axis] > max[axis] {
                return None;
            }
        } else {
            let inv = 1.0 / dir[axis];
            let mut t0 = (min[axis] - origin[axis]) * inv;
            let mut t1 = (max[axis] - origin[axis]) * inv;
            if t0 > t1 {
                std::mem::swap(&mut t0, &mut t1);
            }
            tmin = tmin.max(t0);
            tmax = tmax.min(t1);
            if tmin > tmax {
                return None;
            }
        }
    }
    Some((tmin, tmax))
}

fn test_cell_ray(
    mesh: &MeshTag,
    c: usize,
    r: usize,
    origin: [f32; 3],
    dir: [f32; 3],
    target: ClickTarget,
    default_media_height: i16,
) -> Option<(f32, bool)> {
    let cell = mesh.cell_at(c, r)?;
    if (cell.flags & MESH_FLAG_CELL_VOID) != 0 {
        return None;
    }
    let p00 = cell_corner_world(mesh, c, r, target, default_media_height);
    let p10 = cell_corner_world(mesh, c + 1, r, target, default_media_height);
    let p01 = cell_corner_world(mesh, c, r + 1, target, default_media_height);
    let p11 = cell_corner_world(mesh, c + 1, r + 1, target, default_media_height);

    let (t_hi, t_lo) = if ((c ^ r) & 1) == 0 {
        (
            ray_triangle_intersect(origin, dir, p00, p01, p11),
            ray_triangle_intersect(origin, dir, p00, p11, p10),
        )
    } else {
        (
            ray_triangle_intersect(origin, dir, p00, p01, p10),
            ray_triangle_intersect(origin, dir, p10, p01, p11),
        )
    };

    match (t_hi, t_lo) {
        (Some(a), Some(b)) => {
            if a <= b {
                Some((a, false))
            } else {
                Some((b, true))
            }
        }
        (Some(a), None) => Some((a, false)),
        (None, Some(b)) => Some((b, true)),
        (None, None) => None,
    }
}

pub fn pick_mesh_grid_ray(
    mesh: &MeshTag,
    origin: [f32; 3],
    dir: [f32; 3],
    target: ClickTarget,
    default_media_height: i16,
) -> Option<MeshPickHit> {
    if target == ClickTarget::None {
        return None;
    }
    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    if cw == 0 || ch == 0 || mesh.cells.len() < cw.saturating_mul(ch) {
        return None;
    }

    let half_w = cw as f32 * 0.5;
    let half_d = ch as f32 * 0.5;
    let (t_enter, t_exit) = ray_aabb_intersect(
        origin,
        dir,
        [-half_w, -128.0, -half_d],
        [half_w, 128.0, half_d],
    )?;

    let start_t = t_enter.max(0.0);
    let end_t = t_exit.min(camera_max_pick_distance(cw, ch));
    if end_t < start_t {
        return None;
    }

    let col_start = (half_w - (origin[0] + dir[0] * start_t)).clamp(0.0, (cw as f32) - 1e-4);
    let row_start = ((origin[2] + dir[2] * start_t) + half_d).clamp(0.0, (ch as f32) - 1e-4);

    let dcol = -dir[0];
    let drow = dir[2];

    let mut c = col_start.floor() as isize;
    let mut r = row_start.floor() as isize;

    let step_c: isize = if dcol > 1e-8 {
        1
    } else if dcol < -1e-8 {
        -1
    } else {
        0
    };
    let step_r: isize = if drow > 1e-8 {
        1
    } else if drow < -1e-8 {
        -1
    } else {
        0
    };

    let t_delta_c = if step_c != 0 {
        (1.0 / dcol).abs()
    } else {
        f32::INFINITY
    };
    let t_delta_r = if step_r != 0 {
        (1.0 / drow).abs()
    } else {
        f32::INFINITY
    };

    let mut t_max_c = if step_c > 0 {
        start_t + ((c + 1) as f32 - col_start) / dcol
    } else if step_c < 0 {
        start_t + (c as f32 - col_start) / dcol
    } else {
        f32::INFINITY
    };
    let mut t_max_r = if step_r > 0 {
        start_t + ((r + 1) as f32 - row_start) / drow
    } else if step_r < 0 {
        start_t + (r as f32 - row_start) / drow
    } else {
        f32::INFINITY
    };

    let max_steps = (cw + ch) * 2 + 8;
    let mut best: Option<(f32, usize, usize, bool)> = None;

    for _ in 0..max_steps {
        if c >= 0 && r >= 0 && (c as usize) < cw && (r as usize) < ch {
            let cu = c as usize;
            let ru = r as usize;
            if let Some((t, is_lo)) =
                test_cell_ray(mesh, cu, ru, origin, dir, target, default_media_height)
                && best.is_none_or(|(bt, _, _, _)| t < bt)
            {
                best = Some((t, cu, ru, is_lo));
            }
        }
        let next_t = t_max_c.min(t_max_r);
        if let Some((bt, _, _, _)) = best
            && next_t > bt + 1e-3
        {
            break;
        }
        if next_t > end_t + 1.0 || !next_t.is_finite() {
            break;
        }
        if t_max_c < t_max_r {
            c += step_c;
            t_max_c += t_delta_c;
        } else {
            r += step_r;
            t_max_r += t_delta_r;
        }
        if c < -1 || r < -1 || c > cw as isize || r > ch as isize {
            break;
        }
    }

    let (t, cell_c, cell_r, tri_is_low_nibble) = best?;
    let world_pos = [
        origin[0] + dir[0] * t,
        origin[1] + dir[1] * t,
        origin[2] + dir[2] * t,
    ];
    let col = (half_w - world_pos[0]).clamp(0.0, cw as f32);
    let row = (world_pos[2] + half_d).clamp(0.0, ch as f32);
    Some(MeshPickHit {
        world_pos,
        col,
        row,
        cell_c,
        cell_r,
        tri_is_low_nibble,
        distance: t,
    })
}

fn camera_max_pick_distance(cw: usize, ch: usize) -> f32 {
    ((cw as f32).hypot(ch as f32) + 256.0).max(600.0)
}

pub fn pick_mesh_grid(
    mesh: &MeshTag,
    camera: &EditorCamera,
    cursor_px: [f32; 2],
    viewport_px: [f32; 2],
    target: ClickTarget,
    default_media_height: i16,
) -> Option<MeshPickHit> {
    if target == ClickTarget::None {
        return None;
    }
    let w = viewport_px[0].round().max(1.0) as u32;
    let h = viewport_px[1].round().max(1.0) as u32;
    let (origin, dir) = camera
        .to_camera()
        .screen_ray(cursor_px[0], cursor_px[1], w, h);
    pick_mesh_grid_ray(mesh, origin, dir, target, default_media_height)
}

fn transform_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

pub fn marker_world_aabb(marker: &MarkerOverlayInput) -> ([f32; 3], [f32; 3]) {
    let bounds = marker
        .local_bounds
        .unwrap_or_else(|| default_marker_local_bounds(marker.marker_type));
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for &x in &[bounds.min[0], bounds.max[0]] {
        for &y in &[bounds.min[1], bounds.max[1]] {
            for &z in &[bounds.min[2], bounds.max[2]] {
                let p = transform_point(&marker.model_matrix, [x, y, z]);
                for axis in 0..3 {
                    min[axis] = min[axis].min(p[axis]);
                    max[axis] = max[axis].max(p[axis]);
                }
            }
        }
    }
    let pad = 0.20;
    for axis in 0..3 {
        min[axis] -= pad;
        max[axis] += pad;
    }
    (min, max)
}

pub fn pick_marker_ray(
    markers: &[MarkerOverlayInput],
    origin: [f32; 3],
    dir: [f32; 3],
) -> Option<usize> {
    let mut best: Option<(f32, usize)> = None;
    for (idx, marker) in markers.iter().enumerate() {
        let (min, max) = marker_world_aabb(marker);
        if let Some((t_enter, _)) = ray_aabb_intersect(origin, dir, min, max)
            && best.is_none_or(|(bt, _)| t_enter < bt)
        {
            best = Some((t_enter, idx));
        }
    }
    best.map(|(_, idx)| idx)
}

pub fn pick_marker(
    markers: &[MarkerOverlayInput],
    camera: &EditorCamera,
    cursor_px: [f32; 2],
    viewport_px: [f32; 2],
) -> Option<usize> {
    let w = viewport_px[0].round().max(1.0) as u32;
    let h = viewport_px[1].round().max(1.0) as u32;
    let (origin, dir) = camera
        .to_camera()
        .screen_ray(cursor_px[0], cursor_px[1], w, h);
    pick_marker_ray(markers, origin, dir)
}

pub fn project_world_to_viewport(
    camera: &EditorCamera,
    world_pos: [f32; 3],
    viewport_px: [f32; 2],
) -> Option<[f32; 2]> {
    let w = viewport_px[0].max(1.0);
    let h = viewport_px[1].max(1.0);
    let vp = camera.view_proj(w / h);
    let cols = vp.cols;
    let cx = cols[0][0] * world_pos[0]
        + cols[1][0] * world_pos[1]
        + cols[2][0] * world_pos[2]
        + cols[3][0];
    let cy = cols[0][1] * world_pos[0]
        + cols[1][1] * world_pos[1]
        + cols[2][1] * world_pos[2]
        + cols[3][1];
    let cz = cols[0][2] * world_pos[0]
        + cols[1][2] * world_pos[1]
        + cols[2][2] * world_pos[2]
        + cols[3][2];
    let cw = cols[0][3] * world_pos[0]
        + cols[1][3] * world_pos[1]
        + cols[2][3] * world_pos[2]
        + cols[3][3];
    if cw <= 1e-4 {
        return None;
    }
    let ndc_x = cx / cw;
    let ndc_y = cy / cw;
    let ndc_z = cz / cw;
    if !(0.0..=1.0).contains(&ndc_z) {
        return None;
    }
    let sx = (ndc_x + 1.0) * 0.5 * w;
    let sy = (1.0 - ndc_y) * 0.5 * h;
    Some([sx, sy])
}

pub fn cells_in_screen_rect(
    mesh: &MeshTag,
    camera: &EditorCamera,
    rect_min: [f32; 2],
    rect_max: [f32; 2],
    viewport_px: [f32; 2],
    target: ClickTarget,
    default_media_height: i16,
) -> Vec<usize> {
    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    let min_x = rect_min[0].min(rect_max[0]);
    let max_x = rect_min[0].max(rect_max[0]);
    let min_y = rect_min[1].min(rect_max[1]);
    let max_y = rect_min[1].max(rect_max[1]);
    let mut out = Vec::new();
    for r in 0..ch {
        for c in 0..cw {
            let idx = r * cw + c;
            if let Some(cell) = mesh.cells.get(idx)
                && (cell.flags & MESH_FLAG_CELL_VOID) != 0
            {
                continue;
            }
            let pos = cell_corner_world(mesh, c, r, target, default_media_height);
            if let Some([sx, sy]) = project_world_to_viewport(camera, pos, viewport_px)
                && sx >= min_x
                && sx <= max_x
                && sy >= min_y
                && sy <= max_y
            {
                out.push(idx);
            }
        }
    }
    out
}

pub fn markers_in_screen_rect(
    markers: &[MarkerOverlayInput],
    camera: &EditorCamera,
    rect_min: [f32; 2],
    rect_max: [f32; 2],
    viewport_px: [f32; 2],
) -> Vec<usize> {
    let min_x = rect_min[0].min(rect_max[0]);
    let max_x = rect_min[0].max(rect_max[0]);
    let min_y = rect_min[1].min(rect_max[1]);
    let max_y = rect_min[1].max(rect_max[1]);
    let mut out = Vec::new();
    for (idx, marker) in markers.iter().enumerate() {
        let bounds = marker
            .local_bounds
            .unwrap_or_else(|| default_marker_local_bounds(marker.marker_type));
        let center = transform_point(&marker.model_matrix, bounds.center);
        if let Some([sx, sy]) = project_world_to_viewport(camera, center, viewport_px)
            && sx >= min_x
            && sx <= max_x
            && sy >= min_y
            && sy <= max_y
        {
            out.push(idx);
        }
    }
    out
}

pub fn ray_vertical_axis_y(
    camera: &EditorCamera,
    cursor_px: [f32; 2],
    viewport_px: [f32; 2],
    anchor_world: [f32; 3],
) -> Option<f32> {
    let w = viewport_px[0].round().max(1.0) as u32;
    let h = viewport_px[1].round().max(1.0) as u32;
    let (origin, dir) = camera
        .to_camera()
        .screen_ray(cursor_px[0], cursor_px[1], w, h);
    let axis = [0.0f32, 1.0, 0.0];
    let w0 = sub3(anchor_world, origin);
    let b = dot3(axis, dir);
    let d = dot3(axis, w0);
    let e = dot3(dir, w0);
    let denom = 1.0 - b * b;
    if denom.abs() < 1e-5 {
        return None;
    }
    let t = (b * e - d) / denom;
    Some(anchor_world[1] + t)
}

pub fn ray_horizontal_plane_xz(
    camera: &EditorCamera,
    cursor_px: [f32; 2],
    viewport_px: [f32; 2],
    plane_y: f32,
) -> Option<[f32; 3]> {
    let w = viewport_px[0].round().max(1.0) as u32;
    let h = viewport_px[1].round().max(1.0) as u32;
    camera
        .to_camera()
        .ray_ground_plane(cursor_px[0], cursor_px[1], w, h, plane_y)
}
