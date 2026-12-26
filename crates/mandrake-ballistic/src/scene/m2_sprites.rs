use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_render::{BillboardRenderer, TextureAtlas, create_atlas_from_images_with_offsets};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::M3MeshTag;
use mandrake_tag::mesh::MarkerPaletteEntry;
use mandrake_view::billboard::BillboardInstance;

use crate::m2_target::Myth2TargetContext;

use super::MARKER_FLAG_INVISIBLE;
use super::grsp::group_atlas_shard_runs;

pub(super) struct M2UnitBillboards {
    pub(super) atlas: Option<TextureAtlas>,
    pub(super) instance_buffer: Option<wgpu::Buffer>,
    pub(super) instance_count: u32,
    pub(super) shard_runs: Vec<(u32, std::ops::Range<u32>)>,
    pub(super) fallback_labels: Vec<([f32; 3], String)>,
}

impl M2UnitBillboards {
    pub(super) fn build(
        mesh: &M3MeshTag,
        m2_ctx: &mut Myth2TargetContext,
        m3_archive: Option<&TagArchive>,
        native_m2_units: bool,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &BillboardRenderer,
    ) -> Self {
        let unit_palettes: Vec<&MarkerPaletteEntry> = mesh
            .mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == MarkerPaletteEntry::TYPE_UNIT)
            .collect();

        let mut images: Vec<image::RgbaImage> = Vec::new();
        let mut offsets: Vec<(i16, i16)> = Vec::new();
        let mut world_sizes: Vec<[f32; 2]> = Vec::new();
        let mut sprite_slot_by_m2_tag: HashMap<FourCC, Option<usize>> = HashMap::new();

        let resolved_palettes: Vec<(FourCC, Option<usize>)> = unit_palettes
            .iter()
            .map(|pal| {
                let mapping = mandrake_m3_in_m2::map_m3_unit_to_m2_optional(
                    pal.tag_id,
                    m2_ctx.archive(),
                    m3_archive,
                    native_m2_units,
                );
                let slot = *sprite_slot_by_m2_tag
                    .entry(mapping.m2_tag)
                    .or_insert_with(|| {
                        let decoded = m2_ctx.decode_unit_sprite(mapping.m2_tag)?;
                        let img = image::RgbaImage::from_raw(
                            decoded.width,
                            decoded.height,
                            decoded.rgba.clone(),
                        )?;
                        let idx = images.len();
                        images.push(img);
                        offsets.push((decoded.offset_x, decoded.offset_y));
                        world_sizes.push(decoded.world_size);
                        Some(idx)
                    });
                (mapping.m2_tag, slot)
            })
            .collect();

        let atlas = (!images.is_empty()).then(|| {
            create_atlas_from_images_with_offsets(
                device,
                queue,
                &billboard_renderer.texture_bind_group_layout,
                &images,
                &offsets,
            )
        });

        let half_w = f32::from(mesh.mesh.cell_width) * 0.5;
        let half_d = f32::from(mesh.mesh.cell_height) * 0.5;
        let mut instances: Vec<BillboardInstance> = Vec::new();
        let mut fallback_labels: Vec<([f32; 3], String)> = Vec::new();

        for marker in &mesh.mesh.markers {
            if marker.marker_type != MarkerPaletteEntry::TYPE_UNIT {
                continue;
            }
            let Ok(pidx) = usize::try_from(marker.palette_index) else {
                continue;
            };
            let Some(&(m2_tag, slot)) = resolved_palettes.get(pidx) else {
                continue;
            };
            let col = marker.x as f32 / 512.0;
            let row = marker.y as f32 / 512.0;
            let ground_y = mesh.mesh.terrain_height_at(col, row);
            let raw_y = marker.z as f32 / 512.0;
            let wy = if (raw_y - ground_y) > 0.5 {
                raw_y
            } else {
                ground_y
            };
            let pos = [half_w - col, wy, row - half_d];
            let invisible = (marker.flags & MARKER_FLAG_INVISIBLE) != 0;

            if let (Some(atlas_ref), Some(img_idx)) = (atlas.as_ref(), slot)
                && let Some(mut inst) = atlas_ref.create_instance_with_world_size(
                    img_idx,
                    pos,
                    world_sizes[img_idx],
                    false,
                )
            {
                if invisible {
                    inst.tint = [0.75, 0.85, 1.0, 0.55];
                }
                instances.push(inst);
            } else {
                fallback_labels.push(([pos[0], pos[1] + 0.35, pos[2]], format!("[{m2_tag}]")));
            }
        }

        let instance_count = instances.len() as u32;
        let shard_runs = group_atlas_shard_runs(&instances);
        let instance_buffer = (!instances.is_empty())
            .then(|| BillboardRenderer::create_instance_buffer(device, &instances));

        Self {
            atlas,
            instance_buffer,
            instance_count,
            shard_runs,
            fallback_labels,
        }
    }
}
