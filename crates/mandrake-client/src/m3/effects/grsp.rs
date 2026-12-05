use mandrake_render::{BillboardRenderer, TextureAtlas, create_atlas_from_images_with_offsets};
use mandrake_tag::m3::{GrspTag, SpriTag};
use mandrake_view::billboard::BillboardInstance;

use super::super::map::{M3Map, tag_data};
use super::*;

pub(in crate::m3) struct M3GrspSlotData {
    pub(in crate::m3) img_idx: usize,
    pub(in crate::m3) base_w: f32,
    pub(in crate::m3) base_h: f32,
    pub(in crate::m3) anchor: [f32; 2],
    pub(in crate::m3) density: u16,
    pub(in crate::m3) mask_w: usize,
    pub(in crate::m3) mask_h: usize,
    pub(in crate::m3) mask_pixels: Vec<u8>,
    pub(in crate::m3) colors: Vec<[f32; 4]>,
    pub(in crate::m3) scales: Vec<f32>,
}

pub(in crate::m3) struct M3GrspSystem {
    pub(in crate::m3) atlas: TextureAtlas,
    pub(in crate::m3) slots: Vec<M3GrspSlotData>,
    pub(in crate::m3) last_chunk: Option<(i32, i32)>,
    pub(in crate::m3) instances_buf: DynamicBillboardBuffer,
    pub(in crate::m3) scratch_instances: Vec<BillboardInstance>,
}

pub(in crate::m3) fn grsp_hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

pub(in crate::m3) fn sample_grsp_keyframe(
    colors: &[[f32; 4]],
    scales: &[f32],
    phase: f32,
) -> ([f32; 4], f32) {
    let color = match colors.len() {
        0 => [1.0; 4],
        1 => colors[0],
        n => {
            let scaled = phase.clamp(0.0, 0.999_999) * n as f32;
            let i0 = (scaled as usize) % n;
            let i1 = (i0 + 1) % n;
            let t = scaled.fract();
            let c0 = colors[i0];
            let c1 = colors[i1];
            [
                (c0[0] + (c1[0] - c0[0]) * t).clamp(0.0, 1.0),
                (c0[1] + (c1[1] - c0[1]) * t).clamp(0.0, 1.0),
                (c0[2] + (c1[2] - c0[2]) * t).clamp(0.0, 1.0),
                (c0[3] + (c1[3] - c0[3]) * t).clamp(0.0, 1.0),
            ]
        }
    };
    let scale = match scales.len() {
        0 => 1.0,
        1 => scales[0].max(0.05),
        n => {
            let scaled = phase.clamp(0.0, 0.999_999) * n as f32;
            let i0 = (scaled as usize) % n;
            let i1 = (i0 + 1) % n;
            let t = scaled.fract();
            (scales[i0] + (scales[i1] - scales[i0]) * t).max(0.05)
        }
    };
    (color, scale)
}

impl M3GrspSystem {
    pub(in crate::m3) const CHUNK_RADIUS: i32 = 3;
    pub(in crate::m3) const MAX_VISIBLE_INSTANCES: usize = 48_000;

    pub(in crate::m3) fn new(
        map: &M3Map,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &BillboardRenderer,
    ) -> Option<Self> {
        let grsp_id = map.mesh.ground_sprites_tag?;
        let raw = tag_data(&map.archive, b"grsp", grsp_id)?;
        let grsp = GrspTag::from_bytes(&raw).ok()?;

        let mut images: Vec<image::RgbaImage> = Vec::new();
        let mut offsets: Vec<(i16, i16)> = Vec::new();
        let mut slots: Vec<M3GrspSlotData> = Vec::new();

        for slot in &grsp.slots {
            if slot.density == 0 || slot.mask_jfif.is_empty() {
                continue;
            }
            let Some(tag_id) = slot.sprite_or_model_tag else {
                continue;
            };
            let Some(spri_raw) = tag_data(&map.archive, b"spri", tag_id) else {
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
                &map.archive,
                txst_id,
                layer.stack_index as usize,
                layer.texture_index as usize,
            ) else {
                continue;
            };
            let Some(img) = image::RgbaImage::from_raw(w, h, rgba) else {
                continue;
            };
            let Ok(Some(mask)) = slot.decode_density_mask() else {
                continue;
            };
            if mask.width == 0 || mask.height == 0 {
                continue;
            }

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

            let (colors, scales) = if let Some(anim) = spri.animations.first() {
                (anim.colors.clone(), anim.scales.clone())
            } else {
                (vec![[1.0; 4]], vec![1.0])
            };

            let img_idx = images.len();
            images.push(img);
            offsets.push(((w / 2) as i16, h as i16));
            slots.push(M3GrspSlotData {
                img_idx,
                base_w,
                base_h,
                anchor: [anchor_x, anchor_y],
                density: slot.density,
                mask_w: usize::from(mask.width),
                mask_h: usize::from(mask.height),
                mask_pixels: mask.pixels,
                colors,
                scales,
            });
        }

        if images.is_empty() || slots.is_empty() {
            return None;
        }

        let atlas = create_atlas_from_images_with_offsets(
            device,
            queue,
            &billboard_renderer.texture_bind_group_layout,
            &images,
            &offsets,
        );

        Some(Self {
            atlas,
            slots,
            last_chunk: None,
            instances_buf: DynamicBillboardBuffer::default(),
            scratch_instances: Vec::new(),
        })
    }

    pub(in crate::m3) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        billboard_renderer: &mut BillboardRenderer,
        mesh: &mandrake_tag::mesh::MeshTag,
        camera_target: [f32; 3],
    ) {
        let cw = i32::from(mesh.cell_width);
        let ch = i32::from(mesh.cell_height);
        if cw <= 0 || ch <= 0 {
            return;
        }
        let half_w = cw as f32 * 0.5;
        let half_d = ch as f32 * 0.5;
        let cam_col = (half_w - camera_target[0]).floor() as i32;
        let cam_row = (camera_target[2] + half_d).floor() as i32;
        let chunk = (cam_col >> 4, cam_row >> 4);
        if self.last_chunk == Some(chunk) {
            return;
        }
        self.last_chunk = Some(chunk);

        let max_chunk_x = (cw - 1) >> 4;
        let max_chunk_y = (ch - 1) >> 4;
        let mut chunks: Vec<(i32, i32, i32)> = Vec::new();
        for dy in -Self::CHUNK_RADIUS..=Self::CHUNK_RADIUS {
            let cy_c = chunk.1 + dy;
            if cy_c < 0 || cy_c > max_chunk_y {
                continue;
            }
            for dx in -Self::CHUNK_RADIUS..=Self::CHUNK_RADIUS {
                let cx_c = chunk.0 + dx;
                if cx_c < 0 || cx_c > max_chunk_x {
                    continue;
                }
                chunks.push((dx * dx + dy * dy, cx_c, cy_c));
            }
        }
        chunks.sort_unstable_by_key(|&(d2, cx_c, cy_c)| (d2, cy_c, cx_c));

        self.scratch_instances.clear();
        for &(_, cx_c, cy_c) in &chunks {
            if self.scratch_instances.len() >= Self::MAX_VISIBLE_INSTANCES {
                break;
            }
            let min_x = (cx_c * 16).clamp(0, cw);
            let max_x = ((cx_c + 1) * 16).clamp(0, cw);
            let min_y = (cy_c * 16).clamp(0, ch);
            let max_y = ((cy_c + 1) * 16).clamp(0, ch);

            for (slot_idx, slot) in self.slots.iter().enumerate() {
                let Some(frame) = self.atlas.frames.get(slot.img_idx) else {
                    continue;
                };
                let trials = usize::from(slot.density).min(64);
                for cy in min_y..max_y {
                    let my = ((cy as usize) * slot.mask_h / (ch as usize)).min(slot.mask_h - 1);
                    for cx in min_x..max_x {
                        if self.scratch_instances.len() >= Self::MAX_VISIBLE_INSTANCES {
                            break;
                        }
                        let mx = slot.mask_w
                            - 1
                            - ((cx as usize) * slot.mask_w / (cw as usize)).min(slot.mask_w - 1);
                        let luma = slot.mask_pixels[my * slot.mask_w + mx];
                        if luma < 8 {
                            continue;
                        }
                        let threshold = u32::from(luma) * 257;
                        let cell_seed = (cx as u32).wrapping_mul(374_761_393)
                            ^ (cy as u32).wrapping_mul(668_265_263)
                            ^ (slot_idx as u32).wrapping_mul(2_246_822_519);
                        for t in 0..trials {
                            let h = grsp_hash(
                                cell_seed.wrapping_add((t as u32).wrapping_mul(1_640_531_527)),
                            );
                            if (h & 0xffff) >= threshold {
                                continue;
                            }
                            let h2 = grsp_hash(h ^ 0x9e37_79b9);
                            let jx = ((h2 & 0x1ff) as f32) / 512.0;
                            let jz = (((h2 >> 9) & 0x1ff) as f32) / 512.0;
                            let phase = (((h2 >> 18) & 0xff) as f32) / 256.0;
                            let (tint, kf_scale) =
                                sample_grsp_keyframe(&slot.colors, &slot.scales, phase);
                            let col = cx as f32 + jx;
                            let row = cy as f32 + jz;
                            let y = mesh.terrain_height_at(col, row);
                            self.scratch_instances.push(
                                BillboardInstance {
                                    position: [half_w - col, y, row - half_d],
                                    flags: M3_BILLBOARD_FLAG_CYLINDRICAL
                                        | M3_BILLBOARD_FLAG_PREMULT_ADDITIVE,
                                    size: [slot.base_w * kf_scale, slot.base_h * kf_scale],
                                    uv_min: frame.uv_min,
                                    uv_max: frame.uv_max,
                                    tint,
                                    anchor: slot.anchor,
                                    media: [0.0; 4],
                                    shade_kpqr: [1.0, 0.0, 0.0, 0.0],
                                    shade_xyz: [0.0; 4],
                                }
                                .with_layer(frame.layer)
                                .with_atlas_shard(frame.shard),
                            );
                            if self.scratch_instances.len() >= Self::MAX_VISIBLE_INSTANCES {
                                break;
                            }
                        }
                    }
                    if self.scratch_instances.len() >= Self::MAX_VISIBLE_INSTANCES {
                        break;
                    }
                }
            }
        }

        let _ = billboard_renderer;
        self.instances_buf
            .upload(device, queue, &self.scratch_instances);
    }
}
