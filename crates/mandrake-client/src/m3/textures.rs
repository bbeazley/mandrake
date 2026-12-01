use mandrake_common::FourCC;
use mandrake_m3_render::{M3GroundMarkerRenderer, M3SelectionRenderer};
use mandrake_render::RenderPipelineConfig;
use mandrake_tag::TagArchive;
use mandrake_tag::m3::TxstTag;

use super::map::tag_data;

pub(super) const INGI_TXST_ID: FourCC = FourCC(*b"ingi");
pub(super) fn apply_m3_team_colors_modulate(
    txst: &TxstTag,
    primary: Option<[u8; 3]>,
    secondary: Option<[u8; 3]>,
    rgba: &mut [u8],
    width: u32,
    height: u32,
) {
    let Some(stack) = txst.stacks.first() else {
        return;
    };
    let Some(byte_len) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return;
    };
    if rgba.len() < byte_len {
        return;
    }
    for (flag, color_opt) in [(0x0300u16, primary), (0x0301u16, secondary)] {
        let Some(team_rgb) = color_opt else {
            continue;
        };
        let Some(mask_tex) = stack.textures.iter().find(|t| t.flags == flag) else {
            continue;
        };
        if u32::from(mask_tex.width) != width || u32::from(mask_tex.height) != height {
            continue;
        }
        let Ok(mask_rgba) = mask_tex.decode_rgba() else {
            continue;
        };
        if mask_rgba.len() < byte_len {
            continue;
        }
        let tr = f32::from(team_rgb[0]);
        let tg = f32::from(team_rgb[1]);
        let tb = f32::from(team_rgb[2]);
        for (px, mpx) in rgba[..byte_len]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(mask_rgba[..byte_len].as_chunks::<4>().0)
        {
            let m = f32::from(mpx[0]) / 255.0;
            if m <= 0.01 {
                continue;
            }
            let shade = f32::from(px[1]) / 255.0;
            let nr = (tr * shade).min(255.0);
            let ng = (tg * shade).min(255.0);
            let nb = (tb * shade).min(255.0);
            px[0] = (f32::from(px[0]) * (1.0 - m) + nr * m).round() as u8;
            px[1] = (f32::from(px[1]) * (1.0 - m) + ng * m).round() as u8;
            px[2] = (f32::from(px[2]) * (1.0 - m) + nb * m).round() as u8;
        }
    }
}

pub(super) fn decode_txst_part_rgba(
    archive: &TagArchive,
    id: FourCC,
    primary_color: Option<[u8; 3]>,
    secondary_color: Option<[u8; 3]>,
) -> Option<(u32, u32, Vec<u8>)> {
    let data = tag_data(archive, b"txst", id)?;
    let txst = TxstTag::from_bytes(&data).ok()?;
    let tex = txst.stacks.first()?.textures.first()?;
    // The original engine runs the opaque skmd pass with alpha-test (> 0.5) enabled for all parts;
    // RGB/luma formats decode with alpha 255 while RGBA formats keep their real cutout channel.
    let mut rgba = tex.decode_rgba().ok()?;
    let w = u32::from(tex.width);
    let h = u32::from(tex.height);
    if primary_color.is_some() || secondary_color.is_some() {
        apply_m3_team_colors_modulate(&txst, primary_color, secondary_color, &mut rgba, w, h);
    }
    Some((w, h, rgba))
}

pub(super) fn decode_txst_sprite_rgba_at(
    archive: &TagArchive,
    id: FourCC,
    stack_index: usize,
    texture_index: usize,
) -> Option<(u32, u32, Vec<u8>)> {
    let data = tag_data(archive, b"txst", id)?;
    let txst = TxstTag::from_bytes(&data).ok()?;
    let stack = txst
        .stacks
        .get(stack_index)
        .or_else(|| txst.stacks.first())?;
    let tex = stack
        .textures
        .get(texture_index)
        .or_else(|| stack.textures.first())?;
    let mut rgba = tex.decode_rgba().ok()?;
    // Ground sprites stored as RGB-only JPEG (0x0301) use black as transparent background.
    if matches!(
        tex.format,
        mandrake_tag::m3::TxstFormat::JpegRgb | mandrake_tag::m3::TxstFormat::RawRgb24
    ) {
        for px in rgba.as_chunks_mut::<4>().0 {
            let max_c = px[0].max(px[1]).max(px[2]);
            px[3] = if max_c < 16 {
                0
            } else {
                max_c.saturating_mul(2)
            };
        }
    }
    Some((u32::from(tex.width), u32::from(tex.height), rgba))
}

pub(super) fn decode_txst_m3_spri_rgba_at(
    archive: &TagArchive,
    id: FourCC,
    stack_index: usize,
    texture_index: usize,
) -> Option<(u32, u32, Vec<u8>)> {
    let data = tag_data(archive, b"txst", id)?;
    let txst = TxstTag::from_bytes(&data).ok()?;
    let stack = txst
        .stacks
        .get(stack_index)
        .or_else(|| txst.stacks.first())?;
    let tex = stack
        .textures
        .get(texture_index)
        .or_else(|| stack.textures.first())?;
    let mut rgba = tex.decode_rgba().ok()?;
    // 3-channel sprite textures upload with alpha = 0 so premultiplied blending renders them additively.
    if matches!(
        tex.format,
        mandrake_tag::m3::TxstFormat::JpegRgb | mandrake_tag::m3::TxstFormat::RawRgb24
    ) {
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 0;
        }
    }
    Some((u32::from(tex.width), u32::from(tex.height), rgba))
}

pub(super) fn decode_txst_sprite_rgba(
    archive: &TagArchive,
    id: FourCC,
) -> Option<(u32, u32, Vec<u8>)> {
    decode_txst_sprite_rgba_at(archive, id, 0, 0)
}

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
    use mandrake_tag::m3::open_m3_tags;

    use super::super::map::*;

    use super::super::textures::*;

    #[test]
    fn ingi_txst_loads_all_four_ground_marker_stacks() {
        let game_dir = mandrake_m3_sim::m3_dir();
        if !game_dir.join("tags/small.tag").is_file() {
            return;
        }
        let archive = open_m3_tags(&game_dir).expect("open Myth III tags");
        for stack_idx in 0..4 {
            let (w, h, rgba) = decode_txst_sprite_rgba_at(&archive, INGI_TXST_ID, stack_idx, 0)
                .unwrap_or_else(|| panic!("ingi stack {stack_idx} must decode"));
            assert!(w > 0 && h > 0, "ingi stack {stack_idx} has zero size");
            let visible = rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
            assert!(visible > 0, "ingi stack {stack_idx} has no visible pixels");
        }
    }

    #[test]
    fn decode_txst_part_rgba_preserves_swor_alpha_cutout() {
        let game_dir = mandrake_m3_sim::m3_dir();
        if !game_dir.join("tags/small.tag").is_file() {
            return;
        }
        let map = load_m3_map(&game_dir, None, Some("01yu")).expect("load 01yu map");
        let (w, h, rgba) = decode_txst_part_rgba(&map.archive, FourCC::new(*b"swor"), None, None)
            .expect("decode txst 'swor'");
        assert!(w > 0 && h > 0);
        let transparent = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] < 128)
            .count();
        let opaque = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] >= 128)
            .count();
        assert!(
            transparent > 0 && opaque > 0,
            "expected txst 'swor' to preserve both transparent cutout and opaque pixels, got transparent={transparent} opaque={opaque}"
        );
    }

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
