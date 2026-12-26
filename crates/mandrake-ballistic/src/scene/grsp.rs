use mandrake_m3_render::{
    M3_BILLBOARD_FLAG_PREMULT_ADDITIVE, decode_txst_m3_spri_rgba_at, tag_data,
};
use mandrake_render::{BillboardRenderer, TextureAtlas, create_atlas_from_images_with_offsets};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{GrspTag, M3MeshTag, SpriTag};
use mandrake_view::billboard::BillboardInstance;
use mandrake_view::m3::scatter_grsp_slot;

use super::MAX_EDITOR_GRSP_INSTANCES;

pub(super) struct BallisticGrsp {
    pub(super) atlas: TextureAtlas,
    pub(super) instance_buffer: wgpu::Buffer,
    pub(super) instance_count: u32,
    pub(super) shard_runs: Vec<(u32, std::ops::Range<u32>)>,
}

pub(super) fn build_grsp_instance(
    position: [f32; 3],
    size: [f32; 2],
    anchor: [f32; 2],
    tint: [f32; 4],
    frame: &mandrake_view::billboard::AtlasFrame,
) -> BillboardInstance {
    let mut inst = BillboardInstance::new(position, size, frame.uv_min, frame.uv_max);
    inst.tint = tint;
    inst.anchor = anchor;
    inst.flags = M3_BILLBOARD_FLAG_PREMULT_ADDITIVE;
    inst.with_layer(frame.layer).with_atlas_shard(frame.shard)
}

pub(super) fn group_atlas_shard_runs(
    instances: &[BillboardInstance],
) -> Vec<(u32, std::ops::Range<u32>)> {
    let mut runs: Vec<(u32, std::ops::Range<u32>)> = Vec::new();
    for (idx, inst) in instances.iter().enumerate() {
        let shard = inst.atlas_shard();
        let i = idx as u32;
        match runs.last_mut() {
            Some((last_shard, range)) if *last_shard == shard && range.end == i => {
                range.end = i + 1;
            }
            _ => runs.push((shard, i..i + 1)),
        }
    }
    runs
}

impl BallisticGrsp {
    pub(super) fn build(
        archive: &TagArchive,
        mesh: &M3MeshTag,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &BillboardRenderer,
    ) -> Option<Self> {
        let grsp_id = mesh.ground_sprites_tag?;
        let raw = tag_data(archive, b"grsp", grsp_id)?;
        let grsp = GrspTag::from_bytes(&raw).ok()?;

        let mut images = Vec::new();
        let mut offsets = Vec::new();
        let mut slot_meta = Vec::new();

        for (slot_idx, slot) in grsp.slots.iter().enumerate() {
            if slot.density == 0 || slot.mask_jfif.is_empty() {
                continue;
            }
            let Some(tag_id) = slot.sprite_or_model_tag else {
                continue;
            };
            let Some(spri_raw) = tag_data(archive, b"spri", tag_id) else {
                continue;
            };
            let Ok(spri) = SpriTag::from_bytes(&spri_raw) else {
                continue;
            };
            let Some(layer) = spri.layers.first() else {
                continue;
            };
            let Some(txst_id) = layer.texture_stack else {
                continue;
            };
            let Some((w, h, rgba)) = decode_txst_m3_spri_rgba_at(
                archive,
                txst_id,
                layer.stack_index as usize,
                layer.texture_index as usize,
            ) else {
                continue;
            };
            let Some(img) = image::RgbaImage::from_raw(w, h, rgba) else {
                continue;
            };
            let min_x = layer
                .quad_xy
                .iter()
                .map(|p| p[0])
                .fold(f32::INFINITY, f32::min);
            let max_x = layer
                .quad_xy
                .iter()
                .map(|p| p[0])
                .fold(f32::NEG_INFINITY, f32::max);
            let min_y = layer
                .quad_xy
                .iter()
                .map(|p| p[1])
                .fold(f32::INFINITY, f32::min);
            let max_y = layer
                .quad_xy
                .iter()
                .map(|p| p[1])
                .fold(f32::NEG_INFINITY, f32::max);
            let base_w = (max_x - min_x).abs().max(0.05);
            let base_h = (max_y - min_y).abs().max(0.05);
            let anchor_x = (-min_x / base_w).clamp(0.0, 1.0);
            let anchor_y = (-min_y / base_h).clamp(0.0, 1.0);
            let (tint, anim_scale) = if let Some(anim) = spri.animations.first() {
                (
                    anim.colors.first().copied().unwrap_or([1.0; 4]),
                    anim.scales.first().copied().unwrap_or(1.0).max(0.05),
                )
            } else {
                ([1.0; 4], 1.0)
            };

            let img_idx = images.len();
            images.push(img);
            offsets.push(((w / 2) as i16, h as i16));
            slot_meta.push((
                slot_idx,
                slot,
                img_idx,
                base_w,
                base_h,
                [anchor_x, anchor_y],
                tint,
                anim_scale,
            ));
        }

        if images.is_empty() || slot_meta.is_empty() {
            return None;
        }

        let atlas = create_atlas_from_images_with_offsets(
            device,
            queue,
            &billboard_renderer.texture_bind_group_layout,
            &images,
            &offsets,
        );

        let per_slot_cap = (MAX_EDITOR_GRSP_INSTANCES / slot_meta.len()).max(1);
        let half_w = f32::from(mesh.mesh.cell_width) * 0.5;
        let half_d = f32::from(mesh.mesh.cell_height) * 0.5;
        let mut instances = Vec::new();

        for (slot_idx, slot, img_idx, base_w, base_h, anchor, tint, anim_scale) in slot_meta {
            let Some(frame) = atlas.frame(img_idx) else {
                continue;
            };
            let placements = scatter_grsp_slot(&mesh.mesh, slot, slot_idx as u32, per_slot_cap);
            for p in placements {
                let wx = half_w - p.x;
                let wz = p.z - half_d;
                let wy = mesh.mesh.terrain_height_at(p.x, p.z);
                let s = p.scale * anim_scale;
                instances.push(build_grsp_instance(
                    [wx, wy, wz],
                    [base_w * s, base_h * s],
                    anchor,
                    tint,
                    frame,
                ));
            }
        }

        if instances.is_empty() {
            return None;
        }

        let instance_count = instances.len() as u32;
        let shard_runs = group_atlas_shard_runs(&instances);
        let instance_buffer = BillboardRenderer::create_instance_buffer(device, &instances);
        Some(Self {
            atlas,
            instance_buffer,
            instance_count,
            shard_runs,
        })
    }
}
