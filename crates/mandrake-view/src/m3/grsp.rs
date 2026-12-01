use mandrake_tag::m3::GrspSlot;
use mandrake_tag::mesh::MeshTag;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrspPlacement {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub scale: f32,
}

pub fn scatter_grsp_slot(
    mesh: &MeshTag,
    slot: &GrspSlot,
    slot_index: u32,
    max_instances: usize,
) -> Vec<GrspPlacement> {
    if slot.density == 0 || slot.mask_jfif.is_empty() || max_instances == 0 {
        return Vec::new();
    }
    let Ok(Some(mask)) = slot.decode_density_mask() else {
        return Vec::new();
    };
    if mask.width == 0 || mask.height == 0 {
        return Vec::new();
    }

    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    let mw = usize::from(mask.width);
    let mh = usize::from(mask.height);
    if cw == 0
        || ch == 0
        || mw.checked_mul(mh).is_none_or(|n| mask.pixels.len() < n)
        || cw.checked_mul(ch).is_none_or(|n| mesh.cells.len() < n)
    {
        return Vec::new();
    }
    let mut out = Vec::new();

    // Scale density into a per-cell probability so foliage matches the map's mask without
    // exploding billboard count on large maps.
    let density_prob = (f32::from(slot.density) / 100.0).clamp(0.02, 0.85);

    for cy in 0..ch {
        let my = (cy * mh / ch).min(mh - 1);
        for cx in 0..cw {
            if out.len() >= max_instances {
                return out;
            }
            let mx = (cx * mw / cw).min(mw - 1);
            let luma = mask.pixels[my * mw + mx];
            if luma < 24 {
                continue;
            }
            let cell = &mesh.cells[cy * cw + cx];
            let h = hash_u32(
                (cx as u32)
                    .wrapping_mul(374_761_393)
                    .xor_mix((cy as u32).wrapping_mul(668_265_263))
                    .xor_mix(slot_index.wrapping_mul(2_246_822_519)),
            );
            let r = (h & 0xffff) as f32 / 65535.0;
            let threshold = (f32::from(luma) / 255.0) * density_prob;
            if r > threshold {
                continue;
            }
            let jx = ((h >> 16) & 0xff) as f32 / 255.0;
            let jz = ((h >> 24) & 0xff) as f32 / 255.0;
            let scale = 0.8 + (((h >> 8) & 0xff) as f32 / 255.0) * 0.45;
            out.push(GrspPlacement {
                x: cx as f32 + jx,
                y: f32::from(cell.physical_height) / 512.0,
                z: cy as f32 + jz,
                scale,
            });
        }
    }

    out
}

trait XorMix {
    fn xor_mix(self, other: Self) -> Self;
}

impl XorMix for u32 {
    fn xor_mix(self, other: Self) -> Self {
        (self ^ other).rotate_left(13).wrapping_mul(1_274_126_177)
    }
}

fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}
