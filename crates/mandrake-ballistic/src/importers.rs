use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use image::{ColorType, ImageFormat};
use mandrake_common::FourCC;
use mandrake_tag::m3::jpeg::{decode_jfif_luma, decode_jfif_rgba};
use mandrake_tag::m3::{
    M3_TERRAIN_TILE_INNER, M3_TERRAIN_TILE_SIZE, M3EditableMesh, TxstTag, slice_colormap_to_txst,
};
use mandrake_tag::mesh::Myth2Cell;

use crate::catalog::TagKey;
use crate::overlays::TERRAIN_TYPES;
use crate::project::PluginProject;
use crate::undo::MeshEditCommand;

pub const MEDIA_CELL_FLAGS: u16 = 0x1800;
const WU_PER_CELL_FIXED: f32 = 512.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl LoadedImage {
    pub fn validated_rgba_len(&self) -> Result<usize> {
        let w = usize::try_from(self.width)
            .map_err(|_| anyhow!("Image width {} overflows usize", self.width))?;
        let h = usize::try_from(self.height)
            .map_err(|_| anyhow!("Image height {} overflows usize", self.height))?;
        let expected = w
            .checked_mul(h)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| anyhow!("Image dimensions {}x{} overflow", self.width, self.height))?;
        if self.rgba.len() != expected {
            bail!(
                "RGBA buffer length {} != expected {expected} ({}x{})",
                self.rgba.len(),
                self.width,
                self.height
            );
        }
        Ok(expected)
    }

    pub fn to_rgb(&self) -> Vec<u8> {
        let mut rgb = Vec::with_capacity((self.rgba.len() / 4) * 3);
        for px in self.rgba.as_chunks::<4>().0 {
            rgb.extend_from_slice(&px[0..3]);
        }
        rgb
    }

    pub fn to_luma(&self) -> Vec<u8> {
        let mut luma = Vec::with_capacity(self.rgba.len() / 4);
        for px in self.rgba.as_chunks::<4>().0 {
            let y = (0.299 * f32::from(px[0]) + 0.587 * f32::from(px[1]) + 0.114 * f32::from(px[2]))
                .round()
                .clamp(0.0, 255.0) as u8;
            luma.push(y);
        }
        luma
    }

    pub fn has_non_opaque_alpha(&self) -> bool {
        self.rgba.as_chunks::<4>().0.iter().any(|px| px[3] != 255)
    }
}

fn validated_luma_dims(
    width: u32,
    height: u32,
    luma: &[u8],
    label: &str,
) -> Result<(usize, usize)> {
    if width == 0 || height == 0 {
        bail!("{label} dimensions must be non-zero");
    }
    let w = usize::try_from(width).map_err(|_| anyhow!("{label} width {width} overflows usize"))?;
    let h =
        usize::try_from(height).map_err(|_| anyhow!("{label} height {height} overflows usize"))?;
    let expected = w
        .checked_mul(h)
        .ok_or_else(|| anyhow!("{label} dimensions {width}x{height} overflow"))?;
    if luma.len() != expected {
        bail!(
            "{label} luma buffer length {} != expected {expected}",
            luma.len()
        );
    }
    Ok((w, h))
}

fn validated_mesh_cells(editable: &M3EditableMesh) -> Result<(usize, usize)> {
    let cw = usize::from(editable.mesh.cell_width);
    let ch = usize::from(editable.mesh.cell_height);
    if cw == 0 || ch == 0 {
        bail!("Mesh has zero cell dimensions");
    }
    let expected = cw
        .checked_mul(ch)
        .ok_or_else(|| anyhow!("Mesh dimensions {cw}x{ch} overflow"))?;
    if editable.mesh.cells.len() < expected {
        bail!(
            "Mesh cell buffer length {} < expected {expected} ({cw}x{ch})",
            editable.mesh.cells.len()
        );
    }
    Ok((cw, ch))
}

fn is_jpeg_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] == 0xd8
}

pub fn load_image_from_bytes(bytes: &[u8]) -> Result<LoadedImage> {
    if is_jpeg_bytes(bytes) {
        let decoded = decode_jfif_rgba(bytes).context("Failed to decode JPEG image")?;
        return Ok(LoadedImage {
            width: u32::from(decoded.width),
            height: u32::from(decoded.height),
            rgba: decoded.pixels,
        });
    }
    let dyn_img = image::load_from_memory(bytes).context("Failed to decode image")?;
    let rgba_img = dyn_img.to_rgba8();
    let (width, height) = rgba_img.dimensions();
    Ok(LoadedImage {
        width,
        height,
        rgba: rgba_img.into_raw(),
    })
}

pub fn load_image_from_path(path: &Path) -> Result<LoadedImage> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("Failed to read image file {}", path.display()))?;
    load_image_from_bytes(&bytes)
        .with_context(|| format!("Failed to decode image file {}", path.display()))
}

pub fn load_luma_from_bytes(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    if is_jpeg_bytes(bytes) {
        let decoded = decode_jfif_luma(bytes).context("Failed to decode JPEG luminance")?;
        return Ok((
            u32::from(decoded.width),
            u32::from(decoded.height),
            decoded.pixels,
        ));
    }
    let dyn_img = image::load_from_memory(bytes).context("Failed to decode image")?;
    let luma_img = dyn_img.to_luma8();
    let (width, height) = luma_img.dimensions();
    Ok((width, height, luma_img.into_raw()))
}

pub fn load_luma_from_path(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("Failed to read image file {}", path.display()))?;
    load_luma_from_bytes(&bytes)
        .with_context(|| format!("Failed to decode image file {}", path.display()))
}

pub fn save_rgba_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| anyhow!("Image dimensions overflow"))?;
    if rgba.len() != expected {
        bail!(
            "RGBA buffer length {} != expected {expected} ({width}x{height})",
            rgba.len()
        );
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    image::save_buffer_with_format(
        path,
        rgba,
        width,
        height,
        ColorType::Rgba8,
        ImageFormat::Png,
    )
    .with_context(|| format!("Failed to save PNG {}", path.display()))
}

pub fn save_rgb_png(path: &Path, width: u32, height: u32, rgb: &[u8]) -> Result<()> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(3))
        .ok_or_else(|| anyhow!("Image dimensions overflow"))?;
    if rgb.len() != expected {
        bail!(
            "RGB buffer length {} != expected {expected} ({width}x{height})",
            rgb.len()
        );
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    image::save_buffer_with_format(path, rgb, width, height, ColorType::Rgb8, ImageFormat::Png)
        .with_context(|| format!("Failed to save PNG {}", path.display()))
}

pub fn save_luma_png(path: &Path, width: u32, height: u32, luma: &[u8]) -> Result<()> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| anyhow!("Image dimensions overflow"))?;
    if luma.len() != expected {
        bail!(
            "Luma buffer length {} != expected {expected} ({width}x{height})",
            luma.len()
        );
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    image::save_buffer_with_format(path, luma, width, height, ColorType::L8, ImageFormat::Png)
        .with_context(|| format!("Failed to save PNG {}", path.display()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColormapImportOptions {
    pub quality: u8,
    pub allow_resize: bool,
}

impl Default for ColormapImportOptions {
    fn default() -> Self {
        Self {
            quality: 85,
            allow_resize: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColormapDimensionMatch {
    ExactInner252,
    ExactFull256,
    Resized {
        src_w: u32,
        src_h: u32,
        target_w: u32,
        target_h: u32,
    },
}

impl ColormapDimensionMatch {
    pub fn describe(self) -> String {
        match self {
            Self::ExactInner252 => "exact 252 px/submesh".to_owned(),
            Self::ExactFull256 => "exact 256 px/submesh".to_owned(),
            Self::Resized {
                src_w,
                src_h,
                target_w,
                target_h,
            } => format!("bilinear resized {src_w}x{src_h} -> {target_w}x{target_h}"),
        }
    }
}

pub fn expected_colormap_dimensions(submesh_w: u16, submesh_h: u16) -> ((u32, u32), (u32, u32)) {
    let tiles_x = u32::from(submesh_w) * 2;
    let tiles_y = u32::from(submesh_h) * 2;
    let inner = (
        tiles_x * (M3_TERRAIN_TILE_INNER as u32),
        tiles_y * (M3_TERRAIN_TILE_INNER as u32),
    );
    let full = (
        tiles_x * (M3_TERRAIN_TILE_SIZE as u32),
        tiles_y * (M3_TERRAIN_TILE_SIZE as u32),
    );
    (inner, full)
}

pub fn import_colormap_to_txst(
    img: &LoadedImage,
    submesh_w: u16,
    submesh_h: u16,
    opts: ColormapImportOptions,
) -> Result<(TxstTag, ColormapDimensionMatch)> {
    if img.width == 0 || img.height == 0 {
        bail!("Colormap image dimensions must be non-zero");
    }
    img.validated_rgba_len()?;
    let ((inner_w, inner_h), (full_w, full_h)) = expected_colormap_dimensions(submesh_w, submesh_h);
    let dim_match = if img.width == inner_w && img.height == inner_h {
        ColormapDimensionMatch::ExactInner252
    } else if img.width == full_w && img.height == full_h {
        ColormapDimensionMatch::ExactFull256
    } else if opts.allow_resize {
        ColormapDimensionMatch::Resized {
            src_w: img.width,
            src_h: img.height,
            target_w: inner_w,
            target_h: inner_h,
        }
    } else {
        bail!(
            "Colormap size {}x{} does not match expected {}x{} (252/submesh) or {}x{} (256/submesh)",
            img.width,
            img.height,
            inner_w,
            inner_h,
            full_w,
            full_h
        );
    };

    let txst = slice_colormap_to_txst(
        &img.rgba,
        img.width,
        img.height,
        submesh_w,
        submesh_h,
        opts.quality.clamp(1, 100),
    )?;
    Ok((txst, dim_match))
}

fn allocate_txst_id(project: &PluginProject, preferred: FourCC) -> FourCC {
    let group = FourCC(*b"txst");
    if !project.contains(TagKey::new(group, preferred)) {
        return preferred;
    }
    let mut base = preferred.0;
    for suffix in b"0123456789abcdefghijklmnopqrstuvwxyz" {
        base[3] = *suffix;
        let candidate = FourCC(base);
        if !project.contains(TagKey::new(group, candidate)) {
            return candidate;
        }
    }
    for idx in 0..9999u32 {
        let s = format!("c{idx:03}");
        let arr: [u8; 4] = s.as_bytes()[..4].try_into().unwrap();
        let candidate = FourCC(arr);
        if !project.contains(TagKey::new(group, candidate)) {
            return candidate;
        }
    }
    preferred
}

pub fn apply_colormap_import_to_project(
    project: &mut PluginProject,
    mesh_key: TagKey,
    editable: &mut M3EditableMesh,
    img: &LoadedImage,
    opts: ColormapImportOptions,
) -> Result<(FourCC, ColormapDimensionMatch)> {
    if !project.contains(mesh_key) {
        bail!("Mesh {mesh_key} is not in the active plugin");
    }
    let (txst, dim_match) =
        import_colormap_to_txst(img, editable.mesh.submesh_w, editable.mesh.submesh_h, opts)?;
    let txst_bytes = txst.to_bytes()?;
    let txst_group = FourCC(*b"txst");

    let txst_id = match editable.header.terrain_txst {
        Some(existing_id) if project.contains(TagKey::new(txst_group, existing_id)) => {
            project.replace_tag_data(TagKey::new(txst_group, existing_id), txst_bytes);
            existing_id
        }
        Some(existing_id) => {
            let mesh_name = project
                .get_tag(mesh_key)
                .map(|t| t.header.name_as_str().into_owned())
                .unwrap_or_else(|| mesh_key.id.to_string());
            project.create_tag(txst_group, existing_id, &format!("{mesh_name} Colormap"))?;
            project.replace_tag_data(TagKey::new(txst_group, existing_id), txst_bytes);
            existing_id
        }
        None => {
            let id = allocate_txst_id(project, mesh_key.id);
            let mesh_name = project
                .get_tag(mesh_key)
                .map(|t| t.header.name_as_str().into_owned())
                .unwrap_or_else(|| mesh_key.id.to_string());
            project.create_tag(txst_group, id, &format!("{mesh_name} Colormap"))?;
            project.replace_tag_data(TagKey::new(txst_group, id), txst_bytes);
            id
        }
    };

    editable.header.terrain_txst = Some(txst_id);
    editable.mesh.landscape_tag = txst_id;
    let mesh_bytes = editable.to_bytes()?;
    project.replace_tag_data(mesh_key, mesh_bytes);

    Ok((txst_id, dim_match))
}

fn sample_luma_bilinear(luma: &[u8], width: usize, height: usize, x: f32, y: f32) -> f32 {
    let cx = x.clamp(0.0, (width - 1) as f32);
    let cy = y.clamp(0.0, (height - 1) as f32);
    let x0 = cx.floor() as usize;
    let y0 = cy.floor() as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = cx - x0 as f32;
    let fy = cy - y0 as f32;

    let v00 = f32::from(luma[y0 * width + x0]);
    let v10 = f32::from(luma[y0 * width + x1]);
    let v01 = f32::from(luma[y1 * width + x0]);
    let v11 = f32::from(luma[y1 * width + x1]);
    let top = v00 * (1.0 - fx) + v10 * fx;
    let bot = v01 * (1.0 - fx) + v11 * fx;
    top * (1.0 - fy) + bot * fy
}

fn wu_to_fixed_i16(wu: f32) -> i16 {
    (wu * WU_PER_CELL_FIXED)
        .round()
        .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}

fn cell_render_height_i32(cell: &Myth2Cell) -> i32 {
    i32::from(cell.physical_height) + i32::from(cell.model_index) + 1
}

fn set_cell_heights(cell: &mut Myth2Cell, target: DisplacementTarget, new_height: i16) {
    let old_render = cell_render_height_i32(cell);
    match (target.physics, target.render) {
        (true, true) => {
            cell.physical_height = new_height;
            cell.model_index = -1;
        }
        (true, false) => {
            cell.physical_height = new_height;
            let delta = (old_render - i32::from(new_height) - 1)
                .clamp(i32::from(i16::MIN), i32::from(i16::MAX));
            cell.model_index = delta as i16;
        }
        (false, true) => {
            let delta = (i32::from(new_height) - i32::from(cell.physical_height) - 1)
                .clamp(i32::from(i16::MIN), i32::from(i16::MAX));
            cell.model_index = delta as i16;
        }
        (false, false) => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplacementTarget {
    pub render: bool,
    pub physics: bool,
}

impl Default for DisplacementTarget {
    fn default() -> Self {
        Self {
            render: true,
            physics: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplacementImportOptions {
    pub min_height_wu: f32,
    pub max_height_wu: f32,
    pub target: DisplacementTarget,
    pub modify_markers: bool,
}

impl Default for DisplacementImportOptions {
    fn default() -> Self {
        Self {
            min_height_wu: 0.0,
            max_height_wu: 16.0,
            target: DisplacementTarget::default(),
            modify_markers: true,
        }
    }
}

pub fn cmd_import_displacement(
    editable: &mut M3EditableMesh,
    width: u32,
    height: u32,
    luma: &[u8],
    opts: DisplacementImportOptions,
) -> Result<MeshEditCommand> {
    if !opts.target.render && !opts.target.physics {
        bail!("Select at least one target grid (Render or Physics)");
    }
    let (w, h) = validated_luma_dims(width, height, luma, "Displacement")?;
    let (cw, ch) = validated_mesh_cells(editable)?;

    let mut old_marker_ground: Vec<i32> = Vec::new();
    if opts.modify_markers {
        old_marker_ground.reserve(editable.mesh.markers.len());
        for m in &editable.mesh.markers {
            let col = ((m.x as f32) / WU_PER_CELL_FIXED).clamp(0.0, (cw - 1) as f32);
            let row = ((m.y as f32) / WU_PER_CELL_FIXED).clamp(0.0, (ch - 1) as f32);
            let gy = (editable.mesh.terrain_height_at(col, row) * WU_PER_CELL_FIXED).round() as i32;
            old_marker_ground.push(gy);
        }
    }

    let mut changes = Vec::new();
    for row in 0..ch {
        let sy = if h == ch {
            row as f32
        } else if ch <= 1 {
            0.0
        } else {
            (row as f32 + 0.5) * (h as f32 / ch as f32) - 0.5
        };
        for col in 0..cw {
            let sx = if w == cw {
                col as f32
            } else if cw <= 1 {
                0.0
            } else {
                (col as f32 + 0.5) * (w as f32 / cw as f32) - 0.5
            };
            let sampled = sample_luma_bilinear(luma, w, h, sx, sy) / 255.0;
            let wu = opts.min_height_wu + sampled * (opts.max_height_wu - opts.min_height_wu);
            let fixed = wu_to_fixed_i16(wu);

            let idx = row * cw + col;
            let before = editable.mesh.cells[idx];
            let mut after = before;
            set_cell_heights(&mut after, opts.target, fixed);
            if after != before {
                editable.mesh.cells[idx] = after;
                changes.push((idx, before, after));
            }
        }
    }

    let mut marker_heights = Vec::new();
    if opts.modify_markers && !changes.is_empty() {
        if editable.marker_extras.len() < editable.mesh.markers.len() {
            editable.marker_extras.resize(
                editable.mesh.markers.len(),
                mandrake_tag::m3::M3MarkerExtra::default(),
            );
        }
        let new_grounds: Vec<i32> = editable
            .mesh
            .markers
            .iter()
            .map(|m| {
                let col = ((m.x as f32) / WU_PER_CELL_FIXED).clamp(0.0, (cw - 1) as f32);
                let row = ((m.y as f32) / WU_PER_CELL_FIXED).clamp(0.0, (ch - 1) as f32);
                (editable.mesh.terrain_height_at(col, row) * WU_PER_CELL_FIXED).round() as i32
            })
            .collect();
        for (i, m) in editable.mesh.markers.iter_mut().enumerate() {
            let delta = new_grounds[i] - old_marker_ground[i];
            if delta != 0 {
                let old_z = m.z;
                let old_h = editable.marker_extras[i].height;
                let new_z = old_z.saturating_add(delta);
                m.z = new_z;
                marker_heights.push((i, old_z, old_h, new_z, old_h));
            }
        }
    }

    Ok(MeshEditCommand::Cells {
        label: "Import Displacement Map".to_owned(),
        changes,
        marker_heights,
        affects_water: false,
    })
}

pub fn nearest_terrain_type(r: u8, g: u8, b: u8) -> u8 {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let mut best_idx = 6u8;
    let mut best_dist = f32::INFINITY;
    for info in &TERRAIN_TYPES {
        let dr = rf - info.color[0];
        let dg = gf - info.color[1];
        let db = bf - info.color[2];
        let dist = dr * dr + dg * dg + db * db;
        if dist < best_dist {
            best_dist = dist;
            best_idx = info.index;
        }
    }
    best_idx
}

pub fn cmd_import_terrain_type_map(
    editable: &mut M3EditableMesh,
    img: &LoadedImage,
) -> Result<MeshEditCommand> {
    if img.width == 0 || img.height == 0 {
        bail!("Terrain type map dimensions must be non-zero");
    }
    img.validated_rgba_len()?;
    let w = img.width as usize;
    let h = img.height as usize;
    let (cw, ch) = validated_mesh_cells(editable)?;

    let mut changes = Vec::new();
    for row in 0..ch {
        let py = if h == ch {
            row
        } else {
            (((row as f32 + 0.5) * (h as f32 / ch as f32)).floor() as usize).min(h - 1)
        };
        for col in 0..cw {
            let px = if w == cw {
                col
            } else {
                (((col as f32 + 0.5) * (w as f32 / cw as f32)).floor() as usize).min(w - 1)
            };
            let off = (py * w + px) * 4;
            let terrain = nearest_terrain_type(img.rgba[off], img.rgba[off + 1], img.rgba[off + 2]);
            let nibble_pair = u16::from(terrain & 0x0f) | (u16::from(terrain & 0x0f) << 4);

            let idx = row * cw + col;
            let before = editable.mesh.cells[idx];
            let mut after = before;
            after.flags = (after.flags & !0x00ff) | nibble_pair;
            if after != before {
                editable.mesh.cells[idx] = after;
                changes.push((idx, before, after));
            }
        }
    }

    Ok(MeshEditCommand::Cells {
        label: "Import Terrain Type Map".to_owned(),
        changes,
        marker_heights: Vec::new(),
        affects_water: false,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaHeightMode {
    Constant(f32),
    Scaled { min_wu: f32, max_wu: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaImportOptions {
    pub threshold: u8,
    pub height_mode: MediaHeightMode,
    pub clear_below_threshold: bool,
}

impl Default for MediaImportOptions {
    fn default() -> Self {
        Self {
            threshold: 128,
            height_mode: MediaHeightMode::Constant(0.0),
            clear_below_threshold: true,
        }
    }
}

pub fn cmd_import_media_map(
    editable: &mut M3EditableMesh,
    width: u32,
    height: u32,
    luma: &[u8],
    opts: MediaImportOptions,
) -> Result<MeshEditCommand> {
    let (w, h) = validated_luma_dims(width, height, luma, "Media map")?;
    let (cw, ch) = validated_mesh_cells(editable)?;

    let mut changes = Vec::new();
    for row in 0..ch {
        let sy = if h == ch {
            row as f32
        } else {
            (row as f32 + 0.5) * (h as f32 / ch as f32) - 0.5
        };
        for col in 0..cw {
            let sx = if w == cw {
                col as f32
            } else {
                (col as f32 + 0.5) * (w as f32 / cw as f32) - 0.5
            };
            let val = sample_luma_bilinear(luma, w, h, sx, sy);
            let idx = row * cw + col;
            let before = editable.mesh.cells[idx];
            let mut after = before;
            if val >= f32::from(opts.threshold) {
                after.flags |= MEDIA_CELL_FLAGS;
                let wu = match opts.height_mode {
                    MediaHeightMode::Constant(h_wu) => h_wu,
                    MediaHeightMode::Scaled { min_wu, max_wu } => {
                        let denom = (255.0 - f32::from(opts.threshold)).max(1.0);
                        let t = ((val - f32::from(opts.threshold)) / denom).clamp(0.0, 1.0);
                        min_wu + t * (max_wu - min_wu)
                    }
                };
                after.media_height = wu_to_fixed_i16(wu);
            } else if opts.clear_below_threshold {
                after.flags &= !MEDIA_CELL_FLAGS;
            }
            if after != before {
                editable.mesh.cells[idx] = after;
                changes.push((idx, before, after));
            }
        }
    }

    Ok(MeshEditCommand::Cells {
        label: "Import Media Map".to_owned(),
        changes,
        marker_heights: Vec::new(),
        affects_water: true,
    })
}
