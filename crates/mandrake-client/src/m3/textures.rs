use mandrake_common::FourCC;
#[cfg(test)]
pub(super) use mandrake_m3_render::apply_m3_team_colors_modulate;
#[cfg(all(test, feature = "slow-tests"))]
pub(super) use mandrake_m3_render::decode_txst_part_rgba;
use mandrake_m3_render::{M3GroundMarkerRenderer, M3SelectionRenderer, SpriDef};
pub(super) use mandrake_m3_render::{decode_txst_m3_spri_rgba_at, decode_txst_sprite_rgba_at};
use mandrake_render::RenderPipelineConfig;
use mandrake_tag::TagArchive;
use mandrake_tag::m3::TxstTag;

use super::map::tag_data;

pub(super) const INGI_TXST_ID: FourCC = FourCC(*b"ingi");

pub(super) fn load_m3_ground_marker_renderer(
    archive: &TagArchive,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene_bind_group_layout: &wgpu::BindGroupLayout,
    config: &RenderPipelineConfig,
) -> Option<M3GroundMarkerRenderer> {
    let mut layers = Vec::with_capacity(4);
    for stack_idx in 0..4 {
        let layer = decode_txst_sprite_rgba_at(archive, INGI_TXST_ID, stack_idx, 0)
            .or_else(|| decode_txst_sprite_rgba_at(archive, INGI_TXST_ID, 0, 0))?;
        layers.push(layer);
    }
    M3GroundMarkerRenderer::new(device, queue, scene_bind_group_layout, config, &layers)
}

pub(super) fn decode_sest_luma_alpha(
    tex: &mandrake_tag::m3::TxstTexture,
) -> Option<(u32, u32, Vec<u8>)> {
    let w = u32::from(tex.width);
    let h = u32::from(tex.height);
    let expected = usize::try_from(w)
        .ok()?
        .checked_mul(usize::try_from(h).ok()?)?
        .checked_mul(4)?;
    let decoded = tex.decode_rgba().ok()?;
    if decoded.len() < expected {
        return None;
    }
    let mut rgba = Vec::with_capacity(expected);
    for px in decoded[..expected].as_chunks::<4>().0 {
        let luma = px[0].max(px[1]).max(px[2]);
        rgba.extend_from_slice(&[255, 255, 255, luma]);
    }
    Some((w, h, rgba))
}

fn normalize_ground_fire_layer(w: u32, h: u32, mut rgba: Vec<u8>) -> (u32, u32, Vec<u8>) {
    const FLOOR: u8 = 3;
    let mut peak = 0u8;
    for px in rgba.as_chunks_mut::<4>().0 {
        for ch in px.iter_mut().take(3) {
            *ch = ch.saturating_sub(FLOOR);
            peak = peak.max(*ch);
        }
    }
    if peak > 0 {
        let scale = 255.0 / f32::from(peak);
        for px in rgba.as_chunks_mut::<4>().0 {
            let r = (f32::from(px[0]) * scale).round().clamp(0.0, 255.0) as u8;
            let g = (f32::from(px[1]) * scale).round().clamp(0.0, 255.0) as u8;
            let b = (f32::from(px[2]) * scale).round().clamp(0.0, 255.0) as u8;
            px[0] = r;
            px[1] = g;
            px[2] = b;
            px[3] = r.max(g).max(b);
        }
    } else {
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 0;
        }
    }
    (w, h, rgba)
}

pub(super) fn load_m3_ground_fire_textures(archive: &TagArchive) -> Vec<(u32, u32, Vec<u8>)> {
    let mut layers: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    if let Some(spri_raw) = tag_data(archive, b"spri", FourCC::new(*b"grfi"))
        && let Some(def) = SpriDef::from_bytes(&spri_raw)
    {
        for layer in &def.layers {
            if let Some(txst_bytes) = layer.texture_stack
                && let Some((w, h, rgba)) = decode_txst_m3_spri_rgba_at(
                    archive,
                    FourCC::new(txst_bytes),
                    layer.stack_index as usize,
                    layer.texture_index as usize,
                )
            {
                layers.push(normalize_ground_fire_layer(w, h, rgba));
            }
        }
    }
    if layers.is_empty() {
        for tag in [*b"grf1", *b"grf2", *b"grf3", *b"grf4"] {
            if let Some(raw) = tag_data(archive, b"txst", FourCC::new(tag))
                && let Ok(txst) = TxstTag::from_bytes(&raw)
            {
                for stack_idx in 0..txst.stacks.len() {
                    if let Some((w, h, rgba)) =
                        decode_txst_m3_spri_rgba_at(archive, FourCC::new(tag), stack_idx, 0)
                    {
                        layers.push(normalize_ground_fire_layer(w, h, rgba));
                    }
                }
            }
        }
    }
    layers
}

pub(super) fn load_m3_selection_renderer(
    archive: &TagArchive,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene_bind_group_layout: &wgpu::BindGroupLayout,
    config: &RenderPipelineConfig,
) -> Option<M3SelectionRenderer> {
    let raw = tag_data(archive, b"txst", FourCC::new(*b"sest"))?;
    let txst = TxstTag::from_bytes(&raw).ok()?;
    let stack = txst.stacks.first()?;
    let mut layers = Vec::with_capacity(7);
    for idx in 0..7 {
        let tex = stack.textures.get(idx).or_else(|| stack.textures.first())?;
        layers.push(decode_sest_luma_alpha(tex)?);
    }
    M3SelectionRenderer::new(device, queue, scene_bind_group_layout, config, &layers)
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "slow-tests")]
    use mandrake_tag::m3::open_m3_tags;

    #[cfg(feature = "slow-tests")]
    use super::super::map::*;

    use super::super::textures::*;

    #[test]
    fn apply_m3_team_colors_modulate_handles_truncated_mask_and_overflow() {
        const JPEG_1X1_GRAY: &[u8] = &[
            0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00,
            0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0xff, 0xdb, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02,
            0x03, 0x02, 0x02, 0x03, 0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05,
            0x05, 0x04, 0x04, 0x05, 0x0a, 0x07, 0x07, 0x06, 0x08, 0x0c, 0x0a, 0x0c, 0x0c, 0x0b,
            0x0a, 0x0b, 0x0b, 0x0d, 0x0e, 0x12, 0x10, 0x0d, 0x0e, 0x11, 0x0e, 0x0b, 0x0b, 0x10,
            0x16, 0x10, 0x11, 0x13, 0x14, 0x15, 0x15, 0x15, 0x0c, 0x0f, 0x17, 0x18, 0x16, 0x14,
            0x18, 0x12, 0x14, 0x15, 0x14, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x01, 0x00, 0x01,
            0x01, 0x01, 0x11, 0x00, 0xff, 0xc4, 0x00, 0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x09, 0xff, 0xc4,
            0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xda, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00,
            0x3f, 0x00, 0xd2, 0xcf, 0x20, 0xff, 0xd9,
        ];

        let txst = TxstTag {
            stacks: vec![mandrake_tag::m3::TxstStack {
                flags: 0,
                textures: vec![mandrake_tag::m3::TxstTexture {
                    format: mandrake_tag::m3::TxstFormat::Jpeg8,
                    flags: 0x0300,
                    width: 4,
                    height: 4,
                    metadata: [0; 3],
                    data: JPEG_1X1_GRAY.to_vec(),
                }],
            }],
        };

        let mut rgba = vec![128u8; 4 * 4 * 4];
        let original = rgba.clone();
        apply_m3_team_colors_modulate(&txst, Some([255, 0, 0]), None, &mut rgba, 4, 4);
        assert_eq!(rgba, original);

        apply_m3_team_colors_modulate(
            &txst,
            Some([255, 0, 0]),
            None,
            &mut rgba,
            u32::MAX,
            u32::MAX,
        );
        assert_eq!(rgba, original);

        let sest_tex = mandrake_tag::m3::TxstTexture {
            format: mandrake_tag::m3::TxstFormat::Jpeg8,
            flags: 0,
            width: 4,
            height: 4,
            metadata: [0; 3],
            data: JPEG_1X1_GRAY.to_vec(),
        };
        assert!(decode_sest_luma_alpha(&sest_tex).is_none());
    }
}
