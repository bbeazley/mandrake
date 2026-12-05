use mandrake_ballistic::importers::{
    ColormapImportOptions, DisplacementImportOptions, LoadedImage, MediaImportOptions,
    cmd_import_displacement, cmd_import_media_map, cmd_import_terrain_type_map,
    import_colormap_to_txst,
};
use mandrake_ballistic::txst_editor::{txst_encode_from_image, txst_merge_rgb_and_alpha};
use mandrake_m3_render::{M3DetailRenderer, M3WaterRenderer};
use mandrake_render::{RenderPipelineConfig, TerrainRenderer};
use mandrake_tag::m3::M3EditableMesh;
use mandrake_view::m3::{M3GlobalLight, M3WaterParams};

fn headless_device_queue() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .or_else(|_| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
            ..Default::default()
        }))
    })
    .ok()?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Ballistic Perf Test Device"),
        ..Default::default()
    }))
    .ok()
}

#[test]
fn importers_and_txst_reject_mismatched_and_truncated_buffers() {
    let bad_rgba = LoadedImage {
        width: 8,
        height: 8,
        rgba: vec![255u8; 8 * 8 * 4 - 4],
    };
    assert!(bad_rgba.validated_rgba_len().is_err());

    let overflow_rgba = LoadedImage {
        width: u32::MAX,
        height: u32::MAX,
        rgba: Vec::new(),
    };
    assert!(overflow_rgba.validated_rgba_len().is_err());
    assert!(overflow_rgba.to_rgb().is_empty());
    assert!(overflow_rgba.to_luma().is_empty());

    assert!(import_colormap_to_txst(&bad_rgba, 1, 1, ColormapImportOptions::default()).is_err());

    let mut editable = M3EditableMesh::new_flat(1, 1).expect("flat mesh");
    assert!(cmd_import_terrain_type_map(&mut editable, &bad_rgba).is_err());

    assert!(
        cmd_import_displacement(
            &mut editable,
            4,
            4,
            &[0u8; 15],
            DisplacementImportOptions::default()
        )
        .is_err()
    );
    assert!(
        cmd_import_displacement(
            &mut editable,
            u32::MAX,
            u32::MAX,
            &[],
            DisplacementImportOptions::default()
        )
        .is_err()
    );

    assert!(
        cmd_import_media_map(
            &mut editable,
            4,
            4,
            &[0u8; 15],
            MediaImportOptions::default()
        )
        .is_err()
    );
    assert!(
        cmd_import_media_map(
            &mut editable,
            u32::MAX,
            u32::MAX,
            &[],
            MediaImportOptions::default()
        )
        .is_err()
    );

    let mut truncated = M3EditableMesh::new_flat(1, 1).expect("flat mesh");
    truncated.mesh.cells.truncate(10);
    assert!(
        cmd_import_displacement(
            &mut truncated,
            2,
            2,
            &[128u8; 4],
            DisplacementImportOptions::default()
        )
        .is_err()
    );
    let good_rgba = LoadedImage {
        width: 2,
        height: 2,
        rgba: vec![255u8; 2 * 2 * 4],
    };
    assert!(cmd_import_terrain_type_map(&mut truncated, &good_rgba).is_err());
    assert!(
        cmd_import_media_map(
            &mut truncated,
            2,
            2,
            &[200u8; 4],
            MediaImportOptions::default()
        )
        .is_err()
    );

    assert!(txst_merge_rgb_and_alpha(&bad_rgba, 8, 8, &[255u8; 64], None).is_err());
    assert!(txst_merge_rgb_and_alpha(&good_rgba, 4, 4, &[255u8; 15], None).is_err());
    assert!(txst_merge_rgb_and_alpha(&good_rgba, u32::MAX, u32::MAX, &[], None).is_err());
    assert!(txst_encode_from_image(&bad_rgba, None, false).is_err());
    assert!(txst_encode_from_image(&bad_rgba, None, true).is_err());
}

#[test]
fn detail_update_lightmap_and_water_update_light_operate_in_place() {
    let Some((device, queue)) = headless_device_queue() else {
        return;
    };
    let config = RenderPipelineConfig {
        width: 64,
        height: 64,
        target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let terrain_renderer = TerrainRenderer::new(&device, &queue, &config);
    let mut detail = M3DetailRenderer::new(
        &device,
        &queue,
        &terrain_renderer,
        None,
        (4, 4, &[200u8; 4 * 4 * 4]),
    );
    assert_eq!(detail.textures.lightmap_texture.size().width, 4);
    assert_eq!(detail.textures.lightmap_texture.size().height, 4);

    detail.update_lightmap(&device, &queue, 4, 4, &[120u8; 4 * 4 * 4]);
    assert_eq!(detail.textures.lightmap_texture.size().width, 4);
    assert_eq!(detail.textures.lightmap_texture.size().height, 4);

    detail.update_lightmap(&device, &queue, 8, 8, &[90u8; 8 * 8 * 4]);
    assert_eq!(detail.textures.lightmap_texture.size().width, 8);
    assert_eq!(detail.textures.lightmap_texture.size().height, 8);

    detail.update_lightmap(&device, &queue, 8, 8, &[0u8; 3]);
    assert_eq!(detail.textures.lightmap_texture.size().width, 1);
    assert_eq!(detail.textures.lightmap_texture.size().height, 1);

    let editable = M3EditableMesh::new_flat(1, 1).expect("flat mesh");
    let light0 = M3GlobalLight::default();
    let params = M3WaterParams::default();
    let textures = [None, None, None, None];
    let mut water = M3WaterRenderer::new(
        &device,
        &queue,
        &terrain_renderer.uniform_bind_group_layout,
        &config,
        &editable.mesh,
        &light0,
        &params,
        &textures,
    );
    water.update_time(&queue, 4.25);
    let light1 = M3GlobalLight {
        sun_dir: [3.0, 0.5, 4.0],
        sun_color: [0.95, 0.35, 0.15],
        ..Default::default()
    };
    water.update_light(&queue, &light1);
    let u = water.uniforms();
    assert!((u.sun_dir_time[0] - 0.6).abs() < 1e-5);
    assert!((u.sun_dir_time[1] - 0.5).abs() < 1e-5);
    assert!((u.sun_dir_time[2] - 0.8).abs() < 1e-5);
    assert_eq!(u.sun_dir_time[3], 4.25);
    assert_eq!(u.sun_color_flags[0..3], [0.95, 0.35, 0.15]);
}
