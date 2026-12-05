use mandrake_tag::mesh::MeshTag;
use mandrake_view::m3::{RagdollTerrainQuery, TerrainSample};

use super::MESH_HEIGHT_VOID_WORLD;

pub(in crate::m3) struct M3TerrainQuery<'a> {
    mesh: &'a MeshTag,
    half_w: f32,
    half_d: f32,
}

impl<'a> M3TerrainQuery<'a> {
    pub(in crate::m3) fn new(mesh: &'a MeshTag) -> Self {
        Self {
            mesh,
            half_w: f32::from(mesh.cell_width) * 0.5,
            half_d: f32::from(mesh.cell_height) * 0.5,
        }
    }

    pub(super) fn sample_height_and_water(&self, x: f32, z: f32) -> (f32, Option<f32>) {
        let w = self.mesh.cell_width as usize;
        let h = self.mesh.cell_height as usize;
        if w == 0 || h == 0 || self.mesh.cells.is_empty() {
            return (0.0, None);
        }
        let col = (self.half_w - x).clamp(0.0, (w - 1) as f32);
        let row = (z + self.half_d).clamp(0.0, (h - 1) as f32);
        let x0 = (col.floor() as usize).min(w - 1);
        let y0 = (row.floor() as usize).min(h - 1);
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let tx = col - x0 as f32;
        let ty = row - y0 as f32;

        let cells = &self.mesh.cells;
        let c00 = &cells[y0 * w + x0];
        if (c00.flags & 0x4000) != 0 {
            return (MESH_HEIGHT_VOID_WORLD, None);
        }
        let h00 = f32::from(c00.physical_height) * (1.0 / 512.0);
        let h10 = f32::from(cells[y0 * w + x1].physical_height) * (1.0 / 512.0);
        let h11 = f32::from(cells[y1 * w + x1].physical_height) * (1.0 / 512.0);
        let h01 = f32::from(cells[y1 * w + x0].physical_height) * (1.0 / 512.0);

        let ground_y = if ((x0 ^ y0) & 1) == 0 {
            if tx >= ty {
                h00 + tx * (h10 - h00) + ty * (h11 - h10)
            } else {
                h00 + tx * (h11 - h01) + ty * (h01 - h00)
            }
        } else if tx + ty <= 1.0 {
            h00 + tx * (h10 - h00) + ty * (h01 - h00)
        } else {
            h11 + (1.0 - tx) * (h01 - h11) + (1.0 - ty) * (h10 - h11)
        };

        let water_y = ((c00.flags & 0x4000) == 0
            && (c00.flags & 0x1800) != 0
            && c00.media_height > c00.physical_height)
            .then_some(f32::from(c00.media_height) * (1.0 / 512.0));

        (ground_y, water_y)
    }
}

impl RagdollTerrainQuery for M3TerrainQuery<'_> {
    fn sample(&self, x: f32, z: f32) -> TerrainSample {
        let w = self.mesh.cell_width as usize;
        let h = self.mesh.cell_height as usize;
        if w == 0 || h == 0 || self.mesh.cells.is_empty() {
            return TerrainSample {
                ground_y: 0.0,
                ground_normal: [0.0, 1.0, 0.0],
                water_y: None,
            };
        }
        let col = (self.half_w - x).clamp(0.0, (w - 1) as f32);
        let row = (z + self.half_d).clamp(0.0, (h - 1) as f32);
        let x0 = (col.floor() as usize).min(w - 1);
        let y0 = (row.floor() as usize).min(h - 1);
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let tx = col - x0 as f32;
        let ty = row - y0 as f32;

        let cells = &self.mesh.cells;
        let c00 = &cells[y0 * w + x0];
        if (c00.flags & 0x4000) != 0 {
            return TerrainSample {
                ground_y: MESH_HEIGHT_VOID_WORLD,
                ground_normal: [0.0, 1.0, 0.0],
                water_y: None,
            };
        }
        let h00 = f32::from(c00.physical_height) * (1.0 / 512.0);
        let h10 = f32::from(cells[y0 * w + x1].physical_height) * (1.0 / 512.0);
        let h11 = f32::from(cells[y1 * w + x1].physical_height) * (1.0 / 512.0);
        let h01 = f32::from(cells[y1 * w + x0].physical_height) * (1.0 / 512.0);

        let (ground_y, dh_dcol, dh_drow) = if ((x0 ^ y0) & 1) == 0 {
            if tx >= ty {
                let dcol = h10 - h00;
                let drow = h11 - h10;
                (h00 + tx * dcol + ty * drow, dcol, drow)
            } else {
                let dcol = h11 - h01;
                let drow = h01 - h00;
                (h00 + tx * dcol + ty * drow, dcol, drow)
            }
        } else if tx + ty <= 1.0 {
            let dcol = h10 - h00;
            let drow = h01 - h00;
            (h00 + tx * dcol + ty * drow, dcol, drow)
        } else {
            let dcol = h11 - h01;
            let drow = h11 - h10;
            (
                h11 + (1.0 - tx) * (-dcol) + (1.0 - ty) * (-drow),
                dcol,
                drow,
            )
        };

        let nx = dh_dcol;
        let nz = -dh_drow;
        let inv_len = 1.0 / (nx * nx + 1.0 + nz * nz).sqrt();
        let ground_normal = [nx * inv_len, inv_len, nz * inv_len];

        let water_y = ((c00.flags & 0x4000) == 0
            && (c00.flags & 0x1800) != 0
            && c00.media_height > c00.physical_height)
            .then_some(f32::from(c00.media_height) * (1.0 / 512.0));

        TerrainSample {
            ground_y,
            ground_normal,
            water_y,
        }
    }
}
