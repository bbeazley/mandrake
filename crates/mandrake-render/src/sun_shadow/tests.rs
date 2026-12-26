use super::frustum::{
    SUN_SHADOW_MAX_CASTER_HEIGHT, SUN_SHADOW_MAX_CASTER_REACH, SUN_SHADOW_MAX_HALF_EXTENT,
    SUN_SHADOW_MIN_HALF_Y, normalize3,
};
use super::*;
use crate::mesh::TerrainMesh;
use crate::model::ModelMesh;
use crate::point_shadow::POINT_SHADOW_ALPHA_CUTOFF;
use mandrake_view::billboard::BillboardInstance;

fn mul_mat4_vec4(m: [[f32; 4]; 4], v: [f32; 4]) -> [f32; 4] {
    [
        m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2] + m[3][0] * v[3],
        m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2] + m[3][1] * v[3],
        m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2] + m[3][2] * v[3],
        m[0][3] * v[0] + m[1][3] * v[1] + m[2][3] * v[2] + m[3][3] * v[3],
    ]
}

#[test]
fn sun_shadow_uniforms_size_and_wgsl_parity() {
    assert_eq!(core::mem::size_of::<SunShadowUniforms>(), 128);
    assert_eq!(core::mem::size_of::<SunShadowUniforms>() % 16, 0);

    let scene_module = naga::front::wgsl::parse_str(crate::SCENE_UNIFORMS_WGSL).unwrap();
    let wgsl_size = scene_module
        .types
        .iter()
        .find(|(_, t)| t.name.as_deref() == Some("SunShadowUniforms"))
        .map(|(_, t)| t.inner.size(scene_module.to_ctx()) as usize)
        .expect("missing SunShadowUniforms in scene_uniforms.wgsl");
    assert_eq!(wgsl_size, core::mem::size_of::<SunShadowUniforms>());
}

#[test]
fn ortho_frustum_maps_depth_and_snaps_to_texels() {
    let sun_dir = mandrake_view::water::light_from_angles(14.0, -134.3);
    let base_cfg = SunShadowConfig {
        sun_dir,
        sun_color: [1.0, 0.56, 0.24],
        sun_intensity: 0.65,
        sun_shadow_strength: 0.60,
        sun_softness: DEFAULT_SUN_SOFTNESS,
        focus: [12.3, 1.5, -8.7],
        half_x: 26.0,
        half_y: 12.0,
        cam_right_xz: [0.0, 0.0],
    };
    let f0 = SunShadowFrustum::build(&base_cfg);

    let p_sun = [
        base_cfg.focus[0] + sun_dir[0] * 10.0,
        base_cfg.focus[1] + sun_dir[1] * 10.0,
        base_cfg.focus[2] + sun_dir[2] * 10.0,
    ];
    let p_mid = base_cfg.focus;
    let p_shadow = [
        base_cfg.focus[0] - sun_dir[0] * 10.0,
        base_cfg.focus[1] - sun_dir[1] * 10.0,
        base_cfg.focus[2] - sun_dir[2] * 10.0,
    ];
    let c_sun = mul_mat4_vec4(f0.light_view_proj, [p_sun[0], p_sun[1], p_sun[2], 1.0]);
    let c_mid = mul_mat4_vec4(f0.light_view_proj, [p_mid[0], p_mid[1], p_mid[2], 1.0]);
    let c_shadow = mul_mat4_vec4(
        f0.light_view_proj,
        [p_shadow[0], p_shadow[1], p_shadow[2], 1.0],
    );
    assert!(c_sun[2] > 0.0 && c_sun[2] < c_mid[2] && c_mid[2] < c_shadow[2] && c_shadow[2] < 1.0);
    assert!((c_sun[0] - c_mid[0]).abs() < 1e-5);
    assert!((c_sun[1] - c_mid[1]).abs() < 1e-5);

    let world_pt = [15.25, 2.0, -6.4];
    let clip0 = mul_mat4_vec4(
        f0.light_view_proj,
        [world_pt[0], world_pt[1], world_pt[2], 1.0],
    );
    let uv0 = [clip0[0] * 0.5 + 0.5, 0.5 - clip0[1] * 0.5];

    let mut moved_cfg = base_cfg;
    moved_cfg.focus = [
        base_cfg.focus[0] + 0.37,
        base_cfg.focus[1],
        base_cfg.focus[2] - 0.61,
    ];
    let f1 = SunShadowFrustum::build(&moved_cfg);
    let clip1 = mul_mat4_vec4(
        f1.light_view_proj,
        [world_pt[0], world_pt[1], world_pt[2], 1.0],
    );
    let uv1 = [clip1[0] * 0.5 + 0.5, 0.5 - clip1[1] * 0.5];

    let du_texels = (uv1[0] - uv0[0]) * SUN_SHADOW_MAP_SIZE as f32;
    let dv_texels = (uv1[1] - uv0[1]) * SUN_SHADOW_MAP_SIZE as f32;
    assert!(
        (du_texels - du_texels.round()).abs() < 1e-3,
        "u shift must be an integer texel count: {du_texels}"
    );
    assert!(
        (dv_texels - dv_texels.round()).abs() < 1e-3,
        "v shift must be an integer texel count: {dv_texels}"
    );
}

#[test]
fn gpu_directional_sun_casts_longer_shadow_at_low_elevation_and_zero_when_disabled() {
    fn block_on<F: core::future::Future>(f: F) -> F::Output {
        let mut f = core::pin::pin!(f);
        let waker = core::task::Waker::noop();
        let mut cx = core::task::Context::from_waker(waker);
        loop {
            match f.as_mut().poll(&mut cx) {
                core::task::Poll::Ready(v) => return v,
                core::task::Poll::Pending => std::thread::yield_now(),
            }
        }
    }

    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()
    .or_else(|| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        }))
        .ok()
    });
    let Some(adapter) = adapter else {
        return;
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let size = (128u32, 128u32);
    let config = crate::RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let mut terrain_renderer = crate::TerrainRenderer::new(&device, &queue, &config);
    let mut billboard_renderer = crate::BillboardRenderer::new(&device, &queue, &config);

    let terrain_mesh = TerrainMesh::create_grid(&device, 48, 48, 1.0, |_, _| 0.0);

    let solid_img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255]));
    let sprite_atlas = crate::create_atlas_from_images(
        &device,
        &queue,
        &billboard_renderer.texture_bind_group_layout,
        &[solid_img],
    );
    let frame = sprite_atlas.frame(0).expect("solid frame");
    let caster = BillboardInstance {
        position: [0.0, 0.0, 0.0],
        flags: 0,
        size: [2.0, 3.0],
        uv_min: frame.uv_min,
        uv_max: frame.uv_max,
        tint: [1.0, 1.0, 1.0, 1.0],
        anchor: [0.5, 1.0],
        media: [0.0; 4],
        shade_kpqr: [1.0, 0.0, 0.0, 0.0],
        shade_xyz: [0.0, 0.0, 0.0, frame.layer as f32],
    };
    let billboards = [caster];
    let billboard_buf = billboard_renderer.upload_instances(&device, &queue, &billboards);

    let view = mandrake_view::camera::Mat4::look_at_rh(
        [0.0, 26.0, 0.001],
        [0.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
    );
    let proj =
        mandrake_view::camera::Mat4::perspective_rh_zo(55.0f32.to_radians(), 1.0, 0.5, 100.0);
    let vp = proj.mul_mat4(&view);

    let uniforms = crate::SceneUniforms {
        view_proj: vp.to_cols_array_2d(),
        camera_pos: [0.0, 26.0, 0.001, 1.0],
        ..Default::default()
    };
    terrain_renderer.update_uniforms(&queue, &uniforms);

    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Sun Shadow Test Depth"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let render_frame = |terrain_renderer: &mut crate::TerrainRenderer,
                        sun_map: &SunShadowMap,
                        sun_cfg: Option<&SunShadowConfig>|
     -> Vec<u8> {
        if let Some(cfg) = sun_cfg
            && cfg.is_active()
            && sun_map.ensure_allocated(&device)
        {
            terrain_renderer.attach_sun_shadow_map(&device, sun_map);
        }
        let target =
            crate::interface_scale::OffscreenTarget::new(&device, config.target_format, size);
        let mut encoder = device.create_command_encoder(&Default::default());
        if let Some(cfg) = sun_cfg {
            sun_map.render_myth2_tfl(
                Some(&device),
                &queue,
                &mut encoder,
                cfg,
                &Myth2ShadowScene {
                    terrain_mesh: &terrain_mesh,
                    terrain_vertices: None,
                    opaque_models: &[],
                    opaque_model_bounds: None,
                    billboard_renderer: &billboard_renderer,
                    atlas: &sprite_atlas,
                    team_atlas: None,
                    team_flag: 0,
                    billboard_buf: &billboard_buf,
                    billboards: &billboards,
                    billboard_range: 0..1,
                },
            );
        } else {
            sun_map.upload_disabled(&queue);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Sun Shadow Terrain Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            terrain_renderer.render_terrain(&mut pass, &terrain_mesh, None);
        }
        queue.submit(Some(encoder.finish()));
        target.read(&device, &queue)
    };

    let sun_map = SunShadowMap::new_lazy(None);
    let disabled_none = render_frame(&mut terrain_renderer, &sun_map, None);
    assert!(!sun_map.is_allocated());

    let zero_cfg = SunShadowConfig {
        sun_dir: mandrake_view::water::light_from_angles(14.0, 0.0),
        sun_color: [1.0, 0.8, 0.6],
        sun_intensity: 0.0,
        sun_shadow_strength: 0.0,
        sun_softness: DEFAULT_SUN_SOFTNESS,
        focus: [0.0, 0.0, 0.0],
        half_x: 24.0,
        half_y: 14.0,
        cam_right_xz: [0.0, 0.0],
    };
    let disabled_zero = render_frame(&mut terrain_renderer, &sun_map, Some(&zero_cfg));
    assert!(!sun_map.is_allocated());
    assert_eq!(disabled_none, disabled_zero);

    let low_cfg = SunShadowConfig {
        sun_dir: mandrake_view::water::light_from_angles(14.0, 0.0),
        sun_color: [1.0, 0.7, 0.4],
        sun_intensity: 0.2,
        sun_shadow_strength: 0.65,
        sun_softness: DEFAULT_SUN_SOFTNESS,
        focus: [0.0, 0.0, 0.0],
        half_x: 24.0,
        half_y: 14.0,
        cam_right_xz: [0.0, 0.0],
    };
    let low_pixels = render_frame(&mut terrain_renderer, &sun_map, Some(&low_cfg));
    assert!(sun_map.is_allocated());

    let high_cfg = SunShadowConfig {
        sun_dir: mandrake_view::water::light_from_angles(45.0, 0.0),
        ..low_cfg
    };
    let high_pixels = render_frame(&mut terrain_renderer, &sun_map, Some(&high_cfg));

    let sample_luma = |rgba: &[u8], pos: [f32; 3]| -> f32 {
        let ndc = vp.transform_point3(pos);
        let px = ((ndc[0] * 0.5 + 0.5) * size.0 as f32).clamp(0.0, (size.0 - 1) as f32) as u32;
        let py = ((0.5 - ndc[1] * 0.5) * size.1 as f32).clamp(0.0, (size.1 - 1) as f32) as u32;
        let idx = ((py * size.0 + px) * 4) as usize;
        (f32::from(rgba[idx]) + f32::from(rgba[idx + 1]) + f32::from(rgba[idx + 2])) / (3.0 * 255.0)
    };

    let lit_open_low = sample_luma(&low_pixels, [0.0, 0.0, 6.0]);
    let near_shadow_low = sample_luma(&low_pixels, [1.5, 0.0, 0.0]);
    let far_shadow_low = sample_luma(&low_pixels, [6.5, 0.0, 0.0]);

    let lit_open_high = sample_luma(&high_pixels, [0.0, 0.0, 6.0]);
    let near_shadow_high = sample_luma(&high_pixels, [1.5, 0.0, 0.0]);
    let far_shadow_high = sample_luma(&high_pixels, [6.5, 0.0, 0.0]);

    assert!(
        near_shadow_low < lit_open_low * 0.6,
        "14 deg near point must be shadowed: near={near_shadow_low} open={lit_open_low}"
    );
    assert!(
        far_shadow_low < lit_open_low * 0.6,
        "14 deg far point must be shadowed: far={far_shadow_low} open={lit_open_low}"
    );
    assert!(
        near_shadow_high < lit_open_high * 0.6,
        "45 deg near point must be shadowed: near={near_shadow_high} open={lit_open_high}"
    );
    assert!(
        far_shadow_high > lit_open_high * 0.9,
        "45 deg far point must be unshadowed (shorter shadow): far={far_shadow_high} open={lit_open_high}"
    );

    let disabled_after = render_frame(&mut terrain_renderer, &sun_map, None);
    assert_eq!(disabled_after, disabled_none);
}

#[test]
fn camera_fitted_bounds_are_asymmetric_at_low_sun_and_snap_stably() {
    let sun_dir = mandrake_view::water::light_from_angles(14.0, -134.3);
    let cam =
        mandrake_view::camera::Camera::from_myth_observer([10.0, 9.5, -12.0], 1.57, -0.5, 0.0);
    let bounds = sun_shadow_bounds_for_camera(&cam, 16.0 / 9.0, sun_dir);
    assert!(
        bounds.half_y < bounds.half_x,
        "expected half_y < half_x at 14 deg elevation, got half_x={} half_y={}",
        bounds.half_x,
        bounds.half_y
    );
    assert!(bounds.half_x <= SUN_SHADOW_MAX_HALF_EXTENT);
    assert!(bounds.half_y >= SUN_SHADOW_MIN_HALF_Y);

    let mut panned = cam.clone();
    panned.target[0] += 0.13;
    panned.target[2] -= 0.09;
    let bounds_panned = sun_shadow_bounds_for_camera(&panned, 16.0 / 9.0, sun_dir);
    assert_eq!(bounds.half_x, bounds_panned.half_x);
    assert_eq!(bounds.half_y, bounds_panned.half_y);

    let cfg0 = SunShadowConfig {
        sun_dir,
        sun_color: [1.0, 0.6, 0.3],
        sun_intensity: 0.5,
        sun_shadow_strength: 0.5,
        sun_softness: DEFAULT_SUN_SOFTNESS,
        focus: bounds.focus,
        half_x: bounds.half_x,
        half_y: bounds.half_y,
        cam_right_xz: bounds.cam_right_xz,
    };
    let cfg1 = SunShadowConfig {
        focus: bounds_panned.focus,
        half_x: bounds_panned.half_x,
        half_y: bounds_panned.half_y,
        cam_right_xz: bounds_panned.cam_right_xz,
        ..cfg0
    };
    let f0 = SunShadowFrustum::build(&cfg0);
    let f1 = SunShadowFrustum::build(&cfg1);

    let pt = [cam.target[0], cam.target[1], cam.target[2], 1.0];
    let c0 = mul_mat4_vec4(f0.light_view_proj, pt);
    let c1 = mul_mat4_vec4(f1.light_view_proj, pt);
    let du = ((c1[0] - c0[0]) * 0.5) * SUN_SHADOW_MAP_SIZE as f32;
    let dv = ((c0[1] - c1[1]) * 0.5) * SUN_SHADOW_MAP_SIZE as f32;
    assert!(
        (du - du.round()).abs() < 1e-3,
        "asymmetric u shift must be integer texels: {du}"
    );
    assert!(
        (dv - dv.round()).abs() < 1e-3,
        "asymmetric v shift must be integer texels: {dv}"
    );

    let (cmin, cmax) = bounds.caster_xz_bounds(sun_dir);
    assert!(cmin[0] <= bounds.ground_xz_min[0]);
    assert!(cmax[0] >= bounds.ground_xz_max[0]);
    assert!(cmin[1] <= bounds.ground_xz_min[1]);
    assert!(cmax[1] >= bounds.ground_xz_max[1]);
    let reach =
        (SUN_SHADOW_MAX_CASTER_HEIGHT / sun_dir[1].max(0.08)).min(SUN_SHADOW_MAX_CASTER_REACH);
    let sun_side_x = bounds.ground_xz_min[0] + sun_dir[0] * reach;
    let sun_side_z = bounds.ground_xz_min[1] + sun_dir[2] * reach;
    assert!(sun_side_x >= cmin[0] && sun_side_x <= cmax[0]);
    assert!(sun_side_z >= cmin[1] && sun_side_z <= cmax[1]);
}

#[test]
fn asymmetric_frustum_culling_respects_independent_half_extents() {
    let sun_dir = [0.0, 0.0, 1.0];
    let cfg = SunShadowConfig {
        sun_dir,
        sun_color: [1.0, 1.0, 1.0],
        sun_intensity: 0.5,
        sun_shadow_strength: 0.5,
        sun_softness: DEFAULT_SUN_SOFTNESS,
        focus: [0.0, 0.0, 0.0],
        half_x: 24.0,
        half_y: 10.0,
        cam_right_xz: [0.0, 0.0],
    };
    let f = SunShadowFrustum::build(&cfg);

    assert!(f.intersects_aabb([18.0, -1.0, -1.0], [20.0, 1.0, 1.0]));
    assert!(!f.intersects_aabb([26.0, -1.0, -1.0], [28.0, 1.0, 1.0]));
    assert!(f.intersects_aabb([-1.0, 7.0, -1.0], [1.0, 9.0, 1.0]));
    assert!(!f.intersects_aabb([-1.0, 12.0, -1.0], [1.0, 14.0, 1.0]));

    assert!(f.intersects_sphere([20.0, 0.0, 0.0], 1.0));
    assert!(!f.intersects_sphere([26.0, 0.0, 0.0], 1.0));
    assert!(f.intersects_sphere([0.0, 8.0, 0.0], 1.0));
    assert!(!f.intersects_sphere([0.0, 12.0, 0.0], 1.0));
}

#[test]
fn camera_horizontal_right_matches_view_proj_row0_and_packs_into_face_uniforms() {
    for facing in [0.0f32, 0.7, 1.57, 2.4, -1.1, core::f32::consts::PI] {
        let cam = mandrake_view::camera::Camera::from_myth_observer(
            [10.0, 9.5, -12.0],
            facing,
            -0.45,
            0.0,
        );
        let right_xz = camera_horizontal_right_xz(&cam);
        let vp = cam.view_proj_matrix(16.0 / 9.0);
        let vp_rx = vp.cols[0][0];
        let vp_rz = vp.cols[2][0];
        let vp_len = (vp_rx * vp_rx + vp_rz * vp_rz).sqrt();
        assert!((right_xz[0] - vp_rx / vp_len).abs() < 1e-5);
        assert!((right_xz[1] - vp_rz / vp_len).abs() < 1e-5);

        let sun_dir = mandrake_view::water::light_from_angles(14.0, -134.3);
        let bounds = sun_shadow_bounds_for_camera(&cam, 16.0 / 9.0, sun_dir);
        assert_eq!(bounds.cam_right_xz, right_xz);

        let cfg = SunShadowConfig {
            sun_dir,
            sun_color: [1.0, 0.8, 0.6],
            sun_intensity: 0.5,
            sun_shadow_strength: 0.6,
            sun_softness: DEFAULT_SUN_SOFTNESS,
            focus: bounds.focus,
            half_x: bounds.half_x,
            half_y: bounds.half_y,
            cam_right_xz: bounds.cam_right_xz,
        };
        let face = SunShadowFrustum::build(&cfg).face_uniforms();
        assert_eq!(
            face.params,
            [right_xz[0], POINT_SHADOW_ALPHA_CUTOFF, right_xz[1], 1.0]
        );
    }
}

#[test]
fn gpu_asymmetric_billboard_shadow_is_not_mirrored_front_lit_back_lit_or_flipped() {
    fn block_on<F: core::future::Future>(f: F) -> F::Output {
        let mut f = core::pin::pin!(f);
        let waker = core::task::Waker::noop();
        let mut cx = core::task::Context::from_waker(waker);
        loop {
            match f.as_mut().poll(&mut cx) {
                core::task::Poll::Ready(v) => return v,
                core::task::Poll::Pending => std::thread::yield_now(),
            }
        }
    }

    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()
    .or_else(|| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        }))
        .ok()
    });
    let Some(adapter) = adapter else {
        return;
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let size = (128u32, 128u32);
    let config = crate::RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let mut terrain_renderer = crate::TerrainRenderer::new(&device, &queue, &config);
    let mut billboard_renderer = crate::BillboardRenderer::new(&device, &queue, &config);
    let terrain_mesh = TerrainMesh::create_grid(&device, 48, 48, 1.0, |_, _| 0.0);

    let mut asym_img = image::RgbaImage::new(16, 16);
    for y in 0..16 {
        for x in 0..16 {
            let px = if x < 8 {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            };
            asym_img.put_pixel(x, y, px);
        }
    }
    let sprite_atlas = crate::create_atlas_from_images(
        &device,
        &queue,
        &billboard_renderer.texture_bind_group_layout,
        &[asym_img],
    );
    let frame = sprite_atlas.frame(0).expect("asymmetric frame");

    let cam = mandrake_view::camera::Camera::new([0.0, 0.0, 0.0], 20.0, 0.0, 0.7);
    let cam_right_xz = camera_horizontal_right_xz(&cam);
    assert!(
        (cam_right_xz[0] - 1.0).abs() < 1e-5 && cam_right_xz[1].abs() < 1e-5,
        "expected +X screen-right, got {cam_right_xz:?}"
    );
    let vp = cam.view_proj_matrix(1.0);
    let eye = cam.eye_position();
    let uniforms = crate::SceneUniforms {
        view_proj: vp.to_cols_array_2d(),
        camera_pos: [eye[0], eye[1], eye[2], 1.0],
        ..Default::default()
    };
    terrain_renderer.update_uniforms(&queue, &uniforms);

    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Asymmetric Sun Shadow Test Depth"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let sun_map = SunShadowMap::new(&device);
    terrain_renderer.attach_sun_shadow_map(&device, &sun_map);

    let sample_luma = |rgba: &[u8], pos: [f32; 3]| -> f32 {
        let ndc = vp.transform_point3(pos);
        let px = ((ndc[0] * 0.5 + 0.5) * size.0 as f32).clamp(0.0, (size.0 - 1) as f32) as u32;
        let py = ((0.5 - ndc[1] * 0.5) * size.1 as f32).clamp(0.0, (size.1 - 1) as f32) as u32;
        let idx = ((py * size.0 + px) * 4) as usize;
        (f32::from(rgba[idx]) + f32::from(rgba[idx + 1]) + f32::from(rgba[idx + 2])) / (3.0 * 255.0)
    };

    let render_case = |billboard_renderer: &mut crate::BillboardRenderer,
                       sun_dir: [f32; 3],
                       flags: u32|
     -> Vec<u8> {
        let caster = BillboardInstance {
            position: [0.0, 0.0, 0.0],
            flags,
            size: [4.0, 4.0],
            uv_min: frame.uv_min,
            uv_max: frame.uv_max,
            tint: [1.0, 1.0, 1.0, 1.0],
            anchor: [0.5, 1.0],
            media: [0.0; 4],
            shade_kpqr: [1.0, 0.0, 0.0, 0.0],
            shade_xyz: [0.0, 0.0, 0.0, frame.layer as f32],
        };
        let billboards = [caster];
        let billboard_buf = billboard_renderer.upload_instances(&device, &queue, &billboards);
        let sun_cfg = SunShadowConfig {
            sun_dir,
            sun_color: [1.0, 0.8, 0.6],
            sun_intensity: 0.25,
            sun_shadow_strength: 0.70,
            sun_softness: DEFAULT_SUN_SOFTNESS,
            focus: [0.0, 0.0, 0.0],
            half_x: 16.0,
            half_y: 16.0,
            cam_right_xz,
        };
        let target =
            crate::interface_scale::OffscreenTarget::new(&device, config.target_format, size);
        let mut encoder = device.create_command_encoder(&Default::default());
        sun_map.render_myth2_tfl(
            Some(&device),
            &queue,
            &mut encoder,
            &sun_cfg,
            &Myth2ShadowScene {
                terrain_mesh: &terrain_mesh,
                terrain_vertices: None,
                opaque_models: &[],
                opaque_model_bounds: None,
                billboard_renderer,
                atlas: &sprite_atlas,
                team_atlas: None,
                team_flag: 0,
                billboard_buf: &billboard_buf,
                billboards: &billboards,
                billboard_range: 0..1,
            },
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Asymmetric Sun Shadow Terrain Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            terrain_renderer.render_terrain(&mut pass, &terrain_mesh, None);
        }
        queue.submit(Some(encoder.finish()));
        target.read(&device, &queue)
    };

    let front_sun = normalize3([0.0, 0.5, 1.0], [0.0, 1.0, 0.0]);
    let back_sun = normalize3([0.0, 0.5, -1.0], [0.0, 1.0, 0.0]);

    let front_unflipped = render_case(&mut billboard_renderer, front_sun, 0);
    let open_f = sample_luma(&front_unflipped, [6.0, 0.0, 0.0]);
    let left_f = sample_luma(&front_unflipped, [-1.0, 0.0, -3.0]);
    let right_f = sample_luma(&front_unflipped, [1.0, 0.0, -3.0]);
    assert!(
        left_f < open_f * 0.65 && right_f > open_f * 0.90,
        "front-lit unflipped shadow must fall on screen-left (-X): left={left_f} right={right_f} open={open_f}"
    );

    let back_unflipped = render_case(&mut billboard_renderer, back_sun, 0);
    let open_b = sample_luma(&back_unflipped, [6.0, 0.0, 0.0]);
    let left_b = sample_luma(&back_unflipped, [-1.0, 0.0, 3.0]);
    let right_b = sample_luma(&back_unflipped, [1.0, 0.0, 3.0]);
    assert!(
        left_b < open_b * 0.65 && right_b > open_b * 0.90,
        "back-lit unflipped shadow must stay on screen-left (-X): left={left_b} right={right_b} open={open_b}"
    );

    let front_flipped = render_case(
        &mut billboard_renderer,
        front_sun,
        mandrake_view::billboard::BILLBOARD_FLAG_FLIP_X,
    );
    let open_ff = sample_luma(&front_flipped, [6.0, 0.0, 0.0]);
    let left_ff = sample_luma(&front_flipped, [-1.0, 0.0, -3.0]);
    let right_ff = sample_luma(&front_flipped, [1.0, 0.0, -3.0]);
    assert!(
        right_ff < open_ff * 0.65 && left_ff > open_ff * 0.90,
        "front-lit FLIP_X shadow must fall on screen-right (+X): left={left_ff} right={right_ff} open={open_ff}"
    );

    let back_flipped = render_case(
        &mut billboard_renderer,
        back_sun,
        mandrake_view::billboard::BILLBOARD_FLAG_FLIP_X,
    );
    let open_bf = sample_luma(&back_flipped, [6.0, 0.0, 0.0]);
    let left_bf = sample_luma(&back_flipped, [-1.0, 0.0, 3.0]);
    let right_bf = sample_luma(&back_flipped, [1.0, 0.0, 3.0]);
    assert!(
        right_bf < open_bf * 0.65 && left_bf > open_bf * 0.90,
        "back-lit FLIP_X shadow must stay on screen-right (+X): left={left_bf} right={right_bf} open={open_bf}"
    );
}

#[test]
fn isotropic_pcf_uv_radii_equalize_world_blur_across_asymmetric_frustums() {
    let sun_dir = mandrake_view::water::light_from_angles(14.0, -134.3);
    let asym_cfg = SunShadowConfig {
        sun_dir,
        sun_color: [1.0, 0.7, 0.4],
        sun_intensity: 0.5,
        sun_shadow_strength: 0.6,
        sun_softness: DEFAULT_SUN_SOFTNESS,
        focus: [0.0, 0.0, 0.0],
        half_x: 46.0,
        half_y: 8.0,
        cam_right_xz: [1.0, 0.0],
    };
    let frustum = SunShadowFrustum::build_with_map_size(&asym_cfg, 2048);
    let u = frustum.uniforms(&asym_cfg);
    let [ru, rv] = frustum.pcf_uv_radii();
    assert_eq!(u.pcf_params[0], ru);
    assert_eq!(u.pcf_params[1], rv);
    assert!((u.shadow_params[1] - 1.0 / 2048.0).abs() < 1e-8);

    let world_blur_x = ru * (2.0 * asym_cfg.half_x);
    let world_blur_y = rv * (2.0 * asym_cfg.half_y);
    assert!(
        (world_blur_x - world_blur_y).abs() < 1e-6,
        "world PCF blur must be isotropic: x={world_blur_x} y={world_blur_y}"
    );
    assert!(
        (rv / ru - (asym_cfg.half_x / asym_cfg.half_y)).abs() < 1e-4,
        "UV radius ratio must invert extent ratio: ru={ru} rv={rv}"
    );

    let sym_cfg = SunShadowConfig {
        half_x: 20.0,
        half_y: 20.0,
        ..asym_cfg
    };
    let sym = SunShadowFrustum::build_with_map_size(&sym_cfg, 4096);
    let [su, sv] = sym.pcf_uv_radii();
    let expected = SUN_SHADOW_PCF_RADIUS_TEXELS / 4096.0;
    assert!((su - expected).abs() < 1e-8);
    assert!((sv - expected).abs() < 1e-8);
}

#[test]
fn hilly_terrain_stays_inside_low_sun_ndc_y_bounds() {
    let sun_dir = mandrake_view::water::light_from_angles(14.0, -134.3);
    let cam =
        mandrake_view::camera::Camera::from_myth_observer([10.0, 9.5, -12.0], 1.57, -0.5, 0.0);
    let bounds = sun_shadow_bounds_for_camera(&cam, 16.0 / 9.0, sun_dir);
    let cfg = SunShadowConfig {
        sun_dir,
        sun_color: [1.0, 0.8, 0.6],
        sun_intensity: 0.5,
        sun_shadow_strength: 0.6,
        sun_softness: DEFAULT_SUN_SOFTNESS,
        focus: bounds.focus,
        half_x: bounds.half_x,
        half_y: bounds.half_y,
        cam_right_xz: bounds.cam_right_xz,
    };
    let frustum = SunShadowFrustum::build(&cfg);

    for dy in [-11.0f32, 0.0, 12.0, 15.0] {
        let p = [cam.target[0], cam.target[1] + dy, cam.target[2], 1.0];
        let clip = mul_mat4_vec4(frustum.light_view_proj, p);
        let ndc_y = clip[1] / clip[3];
        assert!(
            ndc_y.abs() <= 1.0,
            "hilly point dy={dy} clipped out of ndc.y: {ndc_y}"
        );
    }

    let cliff_bounds =
        sun_shadow_bounds_for_camera_with_height(&cam, 16.0 / 9.0, sun_dir, |x, _| {
            if x > cam.target[0] {
                cam.target[1] + 24.0
            } else {
                cam.target[1] - 10.0
            }
        });
    let cliff_cfg = SunShadowConfig {
        focus: cliff_bounds.focus,
        half_x: cliff_bounds.half_x,
        half_y: cliff_bounds.half_y,
        ..cfg
    };
    let cliff_frustum = SunShadowFrustum::build(&cliff_cfg);
    let high_clip = mul_mat4_vec4(
        cliff_frustum.light_view_proj,
        [
            cam.target[0] + 4.0,
            cam.target[1] + 24.0,
            cam.target[2],
            1.0,
        ],
    );
    assert!(
        (high_clip[1] / high_clip[3]).abs() <= 1.0,
        "sampled 24-cell cliff must stay inside ndc.y: {}",
        high_clip[1] / high_clip[3]
    );
}

#[test]
fn gpu_clamped_sun_shadow_map_size_propagates_to_storage_and_pass() {
    assert_eq!(clamped_sun_shadow_map_size(0), 1);
    assert_eq!(clamped_sun_shadow_map_size(1024), 1024);
    assert_eq!(clamped_sun_shadow_map_size(16384), SUN_SHADOW_MAP_SIZE);

    fn block_on<F: core::future::Future>(f: F) -> F::Output {
        let mut f = core::pin::pin!(f);
        let waker = core::task::Waker::noop();
        let mut cx = core::task::Context::from_waker(waker);
        loop {
            match f.as_mut().poll(&mut cx) {
                core::task::Poll::Ready(v) => return v,
                core::task::Poll::Pending => std::thread::yield_now(),
            }
        }
    }

    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()
    .or_else(|| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        }))
        .ok()
    });
    let Some(adapter) = adapter else {
        return;
    };
    let mut limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
    let cap = 1024u32.min(adapter.limits().max_texture_dimension_2d);
    limits.max_texture_dimension_2d = cap;
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Clamped Sun Shadow Device"),
        required_limits: limits,
        ..Default::default()
    })) else {
        return;
    };

    let sun_map = SunShadowMap::new(&device);
    assert_eq!(sun_map.map_size(), cap);
    assert_eq!(sun_map.storage()._depth_texture.width(), cap);
    assert_eq!(sun_map.storage()._depth_texture.height(), cap);

    let config = crate::RenderPipelineConfig {
        width: 64,
        height: 64,
        target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let billboard_renderer = crate::BillboardRenderer::new(&device, &queue, &config);
    let terrain_mesh = TerrainMesh::create_grid(&device, 16, 16, 1.0, |_, _| 0.0);
    let solid_img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255]));
    let atlas = crate::create_atlas_from_images(
        &device,
        &queue,
        &billboard_renderer.texture_bind_group_layout,
        &[solid_img],
    );
    let empty_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Empty Billboards"),
        size: core::mem::size_of::<BillboardInstance>() as u64,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
    let sun_cfg = SunShadowConfig {
        sun_dir: mandrake_view::water::light_from_angles(25.0, 45.0),
        sun_color: [1.0, 0.9, 0.7],
        sun_intensity: 0.4,
        sun_shadow_strength: 0.5,
        sun_softness: DEFAULT_SUN_SOFTNESS,
        focus: [0.0, 0.0, 0.0],
        half_x: 20.0,
        half_y: 12.0,
        cam_right_xz: [1.0, 0.0],
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    sun_map.render_myth2_tfl(
        Some(&device),
        &queue,
        &mut encoder,
        &sun_cfg,
        &Myth2ShadowScene {
            terrain_mesh: &terrain_mesh,
            terrain_vertices: None,
            opaque_models: &[],
            opaque_model_bounds: None,
            billboard_renderer: &billboard_renderer,
            atlas: &atlas,
            team_atlas: None,
            team_flag: 0,
            billboard_buf: &empty_buf,
            billboards: &[],
            billboard_range: 0..0,
        },
    );
    queue.submit(Some(encoder.finish()));
    let _ = device.poll(wgpu::PollType::wait_indefinitely());

    let uploaded: SunShadowUniforms = bytemuck::pod_read_unaligned(
        &sun_map
            .last_uniforms
            .lock()
            .unwrap_or_else(|e| e.into_inner())[..],
    );
    assert!((uploaded.shadow_params[1] - 1.0 / cap as f32).abs() < 1e-8);
}

#[test]
fn pcss_uniforms_pack_world_invariant_penumbra_and_disable_at_zero_softness() {
    let sun_dir = mandrake_view::water::light_from_angles(25.0, -134.3);
    let mk_cfg = |sun_softness: f32, half_x: f32, half_y: f32| SunShadowConfig {
        sun_dir,
        sun_color: [1.0, 0.85, 0.65],
        sun_intensity: 0.65,
        sun_shadow_strength: 0.60,
        sun_softness,
        focus: [0.0, 0.0, 0.0],
        half_x,
        half_y,
        cam_right_xz: [1.0, 0.0],
    };

    let cfg0 = mk_cfg(0.0, 24.0, 14.0);
    let f0 = SunShadowFrustum::build_with_map_size(&cfg0, 4096);
    let u0 = f0.uniforms(&cfg0);
    assert_eq!(u0.pcf_params[2], 0.0);
    assert_eq!(u0.pcf_params[3], u0.pcf_params[0]);

    let cfg1 = mk_cfg(1.0, 24.0, 14.0);
    let f1 = SunShadowFrustum::build_with_map_size(&cfg1, 4096);
    let u1 = f1.uniforms(&cfg1);
    assert!(u1.pcf_params[2] > 0.0);
    assert!(u1.pcf_params[3] > u1.pcf_params[0]);

    let cfg2 = mk_cfg(2.0, 24.0, 14.0);
    let f2 = SunShadowFrustum::build_with_map_size(&cfg2, 4096);
    let u2 = f2.uniforms(&cfg2);
    assert!(
        (u2.pcf_params[2] - 2.0 * u1.pcf_params[2]).abs() < 1e-6,
        "penumbra_scale_u must scale linearly with sun_softness: u1={} u2={}",
        u1.pcf_params[2],
        u2.pcf_params[2]
    );

    let cfg_wide = mk_cfg(1.0, 44.0, 24.0);
    let f_wide = SunShadowFrustum::build_with_map_size(&cfg_wide, 4096);
    let u_wide = f_wide.uniforms(&cfg_wide);
    let d_ndc = 6.0 / (f1.back_dist + f1.forward_dist);
    let world_growth_close = (u1.pcf_params[2] * d_ndc) * (2.0 * cfg1.half_x);
    let world_growth_wide = (u_wide.pcf_params[2] * d_ndc) * (2.0 * cfg_wide.half_x);
    assert!(
        (world_growth_close - 6.0 * SUN_PCSS_PENUMBRA_PER_UNIT).abs() < 1e-5
            && (world_growth_close - world_growth_wide).abs() < 1e-5,
        "world penumbra growth must stay invariant across zoom extents: close={world_growth_close} wide={world_growth_wide}"
    );

    let texel = 1.0 / 4096.0;
    let max_texels_1_v = (u1.pcf_params[3] * (u1.pcf_params[1] / u1.pcf_params[0])) / texel;
    assert!(
        (max_texels_1_v - 26.0).abs() < 1e-3,
        "softness=1.0 must scale max texel cap to 26.0: got {max_texels_1_v}"
    );
    let max_texels_2_v = (u2.pcf_params[3] * (u2.pcf_params[1] / u2.pcf_params[0])) / texel;
    assert!(
        (max_texels_2_v - 36.0).abs() < 1e-3,
        "softness=2.0 must scale max texel cap to 36.0: got {max_texels_2_v}"
    );
    let cfg3 = mk_cfg(3.0, 24.0, 14.0);
    let f3 = SunShadowFrustum::build_with_map_size(&cfg3, 4096);
    let u3 = f3.uniforms(&cfg3);
    let max_texels_u = u3.pcf_params[3] / texel;
    let max_texels_v = (u3.pcf_params[3] * (u3.pcf_params[1] / u3.pcf_params[0])) / texel;
    assert!(
        max_texels_u <= SUN_PCSS_MAX_RADIUS_TEXELS + 1e-4
            && (max_texels_v - SUN_PCSS_MAX_RADIUS_TEXELS).abs() < 1e-3,
        "max penumbra UV radius must clamp at SUN_PCSS_MAX_RADIUS_TEXELS: u={max_texels_u} v={max_texels_v}"
    );
}

#[test]
fn gpu_pcss_softens_far_penumbra_and_applies_rayleigh_sky_tint() {
    fn block_on<F: core::future::Future>(f: F) -> F::Output {
        let mut f = core::pin::pin!(f);
        let waker = core::task::Waker::noop();
        let mut cx = core::task::Context::from_waker(waker);
        loop {
            match f.as_mut().poll(&mut cx) {
                core::task::Poll::Ready(v) => return v,
                core::task::Poll::Pending => std::thread::yield_now(),
            }
        }
    }

    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()
    .or_else(|| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        }))
        .ok()
    });
    let Some(adapter) = adapter else {
        return;
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let size = (256u32, 256u32);
    let config = crate::RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let mut terrain_renderer = crate::TerrainRenderer::new(&device, &queue, &config);
    let mut billboard_renderer = crate::BillboardRenderer::new(&device, &queue, &config);
    let terrain_mesh = TerrainMesh::create_grid(&device, 48, 48, 1.0, |_, _| 0.0);

    let solid_img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255]));
    let sprite_atlas = crate::create_atlas_from_images(
        &device,
        &queue,
        &billboard_renderer.texture_bind_group_layout,
        &[solid_img],
    );
    let frame = sprite_atlas.frame(0).expect("solid frame");
    let caster = BillboardInstance {
        position: [0.0, 0.0, 0.0],
        flags: 0,
        size: [4.0, 7.0],
        uv_min: frame.uv_min,
        uv_max: frame.uv_max,
        tint: [1.0, 1.0, 1.0, 1.0],
        anchor: [0.5, 1.0],
        media: [0.0; 4],
        shade_kpqr: [1.0, 0.0, 0.0, 0.0],
        shade_xyz: [0.0, 0.0, 0.0, frame.layer as f32],
    };
    let billboards = [caster];
    let billboard_buf = billboard_renderer.upload_instances(&device, &queue, &billboards);

    let view = mandrake_view::camera::Mat4::look_at_rh(
        [4.5, 16.0, 0.001],
        [4.5, 0.0, 0.0],
        [0.0, 0.0, -1.0],
    );
    let proj =
        mandrake_view::camera::Mat4::perspective_rh_zo(45.0f32.to_radians(), 1.0, 0.5, 100.0);
    let vp = proj.mul_mat4(&view);

    let uniforms = crate::SceneUniforms {
        view_proj: vp.to_cols_array_2d(),
        camera_pos: [4.5, 16.0, 0.001, 1.0],
        ..Default::default()
    };
    terrain_renderer.update_uniforms(&queue, &uniforms);

    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("PCSS Test Depth"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let sun_map = SunShadowMap::new(&device);
    terrain_renderer.attach_sun_shadow_map(&device, &sun_map);

    let render_softness =
        |terrain_renderer: &mut crate::TerrainRenderer, sun_softness: f32| -> Vec<u8> {
            let sun_cfg = SunShadowConfig {
                sun_dir: mandrake_view::water::light_from_angles(28.0, 0.0),
                sun_color: [1.0, 0.9, 0.75],
                sun_intensity: 0.0,
                sun_shadow_strength: 0.70,
                sun_softness,
                focus: [4.5, 0.0, 0.0],
                half_x: 32.0,
                half_y: 32.0,
                cam_right_xz: [0.0, -1.0],
            };
            let target =
                crate::interface_scale::OffscreenTarget::new(&device, config.target_format, size);
            let mut encoder = device.create_command_encoder(&Default::default());
            sun_map.render_myth2_tfl(
                Some(&device),
                &queue,
                &mut encoder,
                &sun_cfg,
                &Myth2ShadowScene {
                    terrain_mesh: &terrain_mesh,
                    terrain_vertices: None,
                    opaque_models: &[],
                    opaque_model_bounds: None,
                    billboard_renderer: &billboard_renderer,
                    atlas: &sprite_atlas,
                    team_atlas: None,
                    team_flag: 0,
                    billboard_buf: &billboard_buf,
                    billboards: &billboards,
                    billboard_range: 0..1,
                },
            );
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("PCSS Terrain Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        depth_slice: None,
                        view: &target.view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: None,
                    multiview_mask: None,
                });
                terrain_renderer.render_terrain(&mut pass, &terrain_mesh, None);
            }
            queue.submit(Some(encoder.finish()));
            target.read(&device, &queue)
        };

    let hard_rgba = render_softness(&mut terrain_renderer, 0.0);
    let soft_rgba = render_softness(&mut terrain_renderer, 1.0);

    let sample_rgb = |rgba: &[u8], pos: [f32; 3]| -> [f32; 3] {
        let ndc = vp.transform_point3(pos);
        let px = ((ndc[0] * 0.5 + 0.5) * size.0 as f32).clamp(0.0, (size.0 - 1) as f32) as u32;
        let py = ((0.5 - ndc[1] * 0.5) * size.1 as f32).clamp(0.0, (size.1 - 1) as f32) as u32;
        let idx = ((py * size.0 + px) * 4) as usize;
        [
            f32::from(rgba[idx]) / 255.0,
            f32::from(rgba[idx + 1]) / 255.0,
            f32::from(rgba[idx + 2]) / 255.0,
        ]
    };

    let deep_shadow = sample_rgb(&soft_rgba, [5.0, 0.0, 0.0]);
    assert!(
        deep_shadow[2] > deep_shadow[1] && deep_shadow[1] > deep_shadow[0],
        "Rayleigh sky shadow fill must keep cool blue > green > warm red on neutral terrain: {deep_shadow:?}"
    );

    let lit_luma = {
        let c = sample_rgb(&soft_rgba, [4.5, 0.0, 5.0]);
        (c[0] + c[1] + c[2]) / 3.0
    };
    let umbra_luma = (deep_shadow[0] + deep_shadow[1] + deep_shadow[2]) / 3.0;
    let count_penumbra_row = |rgba: &[u8], x_throw: f32| -> usize {
        let mut penumbra_px = 0usize;
        for step in 0..160 {
            let z = 1.0 + step as f32 * 0.02;
            let c = sample_rgb(rgba, [x_throw, 0.0, z]);
            let luma = (c[0] + c[1] + c[2]) / 3.0;
            let t = (luma - umbra_luma) / (lit_luma - umbra_luma).max(1.0e-4);
            if t > 0.08 && t < 0.92 {
                penumbra_px += 1;
            }
        }
        penumbra_px
    };

    let far_hard_penumbra = count_penumbra_row(&hard_rgba, 8.5);
    let far_soft_penumbra = count_penumbra_row(&soft_rgba, 8.5);
    let near_soft_penumbra = count_penumbra_row(&soft_rgba, 0.35);
    assert!(
        far_soft_penumbra > far_hard_penumbra + 6,
        "PCSS far penumbra must be wider than hard PCF: soft={far_soft_penumbra} hard={far_hard_penumbra}"
    );
    assert!(
        far_soft_penumbra > near_soft_penumbra + 6,
        "PCSS must contact-harden near the caster base: near={near_soft_penumbra} far={far_soft_penumbra}"
    );
}

#[test]
fn gpu_model_vertical_facade_warms_without_boosting_horizontal_deck_and_preserves_headroom() {
    fn block_on<F: core::future::Future>(f: F) -> F::Output {
        let mut f = core::pin::pin!(f);
        let waker = core::task::Waker::noop();
        let mut cx = core::task::Context::from_waker(waker);
        loop {
            match f.as_mut().poll(&mut cx) {
                core::task::Poll::Ready(v) => return v,
                core::task::Poll::Pending => std::thread::yield_now(),
            }
        }
    }

    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()
    .or_else(|| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        }))
        .ok()
    });
    let Some(adapter) = adapter else {
        return;
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let size = (64u32, 64u32);
    let config = crate::RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let mut terrain_renderer = crate::TerrainRenderer::new(&device, &queue, &config);
    let model_renderer = crate::ModelRenderer::new(&device, &queue, &config);
    let billboard_renderer = crate::BillboardRenderer::new(&device, &queue, &config);
    let terrain_mesh = TerrainMesh::create_grid(&device, 8, 8, 1.0, |_, _| -10.0);
    let solid_img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255]));
    let atlas = crate::create_atlas_from_images(
        &device,
        &queue,
        &billboard_renderer.texture_bind_group_layout,
        &[solid_img],
    );
    let empty_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Empty Billboards"),
        size: core::mem::size_of::<BillboardInstance>() as u64,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });

    let view =
        mandrake_view::camera::Mat4::look_at_rh([0.0, 0.0, 6.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let proj = mandrake_view::camera::Mat4::perspective_rh_zo(45.0f32.to_radians(), 1.0, 0.5, 50.0);
    let vp = proj.mul_mat4(&view);

    let scene_uniforms = crate::SceneUniforms {
        view_proj: vp.to_cols_array_2d(),
        camera_pos: [0.0, 0.0, 6.0, 1.0],
        ..Default::default()
    }
    .with_lighting([0.72, 0.76, 0.86], true, &[]);
    terrain_renderer.update_uniforms(&queue, &scene_uniforms);

    let sun_map = SunShadowMap::new(&device);
    terrain_renderer.attach_sun_shadow_map(&device, &sun_map);

    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Model Facade Test Depth"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let (_model_buf, model_bg) = model_renderer.create_model_bind_group(
        &device,
        &crate::ModelUniforms::default().model_matrix,
        &[1.0, 1.0, 1.0, 1.0],
    );

    let sun_dir = normalize3([0.0, 0.50, 0.8660254], [0.0, 1.0, 0.0]);
    let sun_cfg = SunShadowConfig {
        sun_dir,
        sun_color: [1.0, 0.88, 0.68],
        sun_intensity: 0.60,
        sun_shadow_strength: 0.45,
        sun_softness: 1.0,
        focus: [0.0, 0.0, 0.0],
        half_x: 16.0,
        half_y: 16.0,
        cam_right_xz: [1.0, 0.0],
    };

    let render_quad = |normal: [f32; 3], albedo_u8: u8| -> [f32; 3] {
        let verts = [
            mandrake_view::model::ModelVertex::new([-2.0, -2.0, 0.0], normal, [0.0, 1.0]),
            mandrake_view::model::ModelVertex::new([2.0, -2.0, 0.0], normal, [1.0, 1.0]),
            mandrake_view::model::ModelVertex::new([2.0, 2.0, 0.0], normal, [1.0, 0.0]),
            mandrake_view::model::ModelVertex::new([-2.0, 2.0, 0.0], normal, [0.0, 0.0]),
        ];
        let mesh = ModelMesh::from_raw(&device, "facade_test_quad", &verts, &[0, 1, 2, 0, 2, 3]);
        let tex_img =
            image::RgbaImage::from_pixel(4, 4, image::Rgba([albedo_u8, albedo_u8, albedo_u8, 255]));
        let tex_bg =
            model_renderer.create_texture_bind_group(&device, &queue, &tex_img, Some("albedo"));
        let target =
            crate::interface_scale::OffscreenTarget::new(&device, config.target_format, size);
        let mut encoder = device.create_command_encoder(&Default::default());
        sun_map.render_myth2_tfl(
            Some(&device),
            &queue,
            &mut encoder,
            &sun_cfg,
            &Myth2ShadowScene {
                terrain_mesh: &terrain_mesh,
                terrain_vertices: None,
                opaque_models: &[],
                opaque_model_bounds: None,
                billboard_renderer: &billboard_renderer,
                atlas: &atlas,
                team_atlas: None,
                team_flag: 0,
                billboard_buf: &empty_buf,
                billboards: &[],
                billboard_range: 0..0,
            },
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Model Facade Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            model_renderer.render(
                &mut pass,
                &terrain_renderer.uniform_bind_group,
                Some(&tex_bg),
                Some(&model_bg),
                &mesh,
            );
        }
        queue.submit(Some(encoder.finish()));
        let px = target.read(&device, &queue);
        let idx = (((size.1 / 2) * size.0 + (size.0 / 2)) * 4) as usize;
        [
            f32::from(px[idx]) / 255.0,
            f32::from(px[idx + 1]) / 255.0,
            f32::from(px[idx + 2]) / 255.0,
        ]
    };

    let lit_vertical = render_quad([0.0, 0.0, 1.0], 68);
    let lit_horizontal_deck = render_quad([0.0, 1.0, 0.0], 68);
    assert!(
        lit_vertical[0] > lit_horizontal_deck[0] + 0.14,
        "sun-facing vertical facade must receive warm broadside sun boost over horizontal deck: facade={lit_vertical:?} deck={lit_horizontal_deck:?}"
    );
    assert!(
        lit_vertical[0] > lit_vertical[2],
        "sun-facing vertical facade must warm toward sunlight hue: {lit_vertical:?}"
    );

    let bright_whitewash = render_quad([0.0, 0.0, 1.0], 215);
    assert!(
        bright_whitewash[0] < 0.99 && bright_whitewash[1] < 0.99,
        "albedo headroom and shoulder compression must prevent bright facade blow-out: {bright_whitewash:?}"
    );

    let shaded_roof = render_quad([0.0, 0.92, -0.39], 80);
    let shaded_wall = render_quad([0.0, 0.0, -1.0], 80);
    assert!(
        shaded_roof[2] > shaded_wall[2],
        "upward-facing roof must receive stronger zenith sky-dome blue fill than shaded vertical wall: roof={shaded_roof:?} wall={shaded_wall:?}"
    );
}

#[test]
fn gpu_lowered_terrain_vertices_override_prevents_raised_water_surface_shadowing_riverbed() {
    fn block_on<F: core::future::Future>(f: F) -> F::Output {
        let mut f = core::pin::pin!(f);
        let waker = core::task::Waker::noop();
        let mut cx = core::task::Context::from_waker(waker);
        loop {
            match f.as_mut().poll(&mut cx) {
                core::task::Poll::Ready(v) => return v,
                core::task::Poll::Pending => std::thread::yield_now(),
            }
        }
    }

    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()
    .or_else(|| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        }))
        .ok()
    });
    let Some(adapter) = adapter else {
        return;
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let size = (64u32, 64u32);
    let config = crate::RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let mut terrain_renderer = crate::TerrainRenderer::new(&device, &queue, &config);
    let mut billboard_renderer = crate::BillboardRenderer::new(&device, &queue, &config);

    let raised_water_mesh = TerrainMesh::create_grid(&device, 24, 24, 1.0, |_, _| 1.5);
    let lowered_riverbed_mesh = TerrainMesh::create_grid(&device, 24, 24, 1.0, |_, _| 0.0);

    let solid_img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255]));
    let sprite_atlas = crate::create_atlas_from_images(
        &device,
        &queue,
        &billboard_renderer.texture_bind_group_layout,
        &[solid_img],
    );
    let empty_buf = billboard_renderer.upload_instances(&device, &queue, &[]);

    let view = mandrake_view::camera::Mat4::look_at_rh(
        [0.0, 18.0, 0.001],
        [0.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
    );
    let proj =
        mandrake_view::camera::Mat4::perspective_rh_zo(55.0f32.to_radians(), 1.0, 0.5, 100.0);
    let vp = proj.mul_mat4(&view);

    terrain_renderer.update_uniforms(
        &queue,
        &crate::SceneUniforms {
            view_proj: vp.to_cols_array_2d(),
            camera_pos: [0.0, 18.0, 0.001, 1.0],
            ..Default::default()
        },
    );

    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Riverbed Shadow Test Depth"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let sun_map = SunShadowMap::new(&device);
    terrain_renderer.attach_sun_shadow_map(&device, &sun_map);

    let sun_cfg = SunShadowConfig {
        sun_dir: mandrake_view::water::light_from_angles(25.0, 0.0),
        sun_color: [1.0, 0.9, 0.8],
        sun_intensity: 0.75,
        sun_shadow_strength: 0.85,
        sun_softness: DEFAULT_SUN_SOFTNESS,
        focus: [0.0, 0.0, 0.0],
        half_x: 16.0,
        half_y: 16.0,
        cam_right_xz: [0.0, 0.0],
    };

    let render_center_luma = |terrain_vertices: Option<&wgpu::Buffer>| -> f32 {
        let target =
            crate::interface_scale::OffscreenTarget::new(&device, config.target_format, size);
        let mut encoder = device.create_command_encoder(&Default::default());
        sun_map.render_myth2_tfl(
            Some(&device),
            &queue,
            &mut encoder,
            &sun_cfg,
            &Myth2ShadowScene {
                terrain_mesh: &raised_water_mesh,
                terrain_vertices,
                opaque_models: &[],
                opaque_model_bounds: None,
                billboard_renderer: &billboard_renderer,
                atlas: &sprite_atlas,
                team_atlas: None,
                team_flag: 0,
                billboard_buf: &empty_buf,
                billboards: &[],
                billboard_range: 0..0,
            },
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Riverbed Shadow Test Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            terrain_renderer.render_terrain(&mut pass, &lowered_riverbed_mesh, None);
        }
        queue.submit(Some(encoder.finish()));
        let rgba = target.read(&device, &queue);
        let idx = (((size.1 / 2) * size.0 + (size.0 / 2)) * 4) as usize;
        (f32::from(rgba[idx]) + f32::from(rgba[idx + 1]) + f32::from(rgba[idx + 2])) / (3.0 * 255.0)
    };

    let shadowed_luma = render_center_luma(None);
    let lit_luma = render_center_luma(Some(&lowered_riverbed_mesh.vertex_buffer));
    assert!(
        lit_luma > shadowed_luma + 0.08,
        "passing lowered riverbed vertices must stop the raised water surface from shadowing the riverbed: lit={lit_luma:.4} shadowed={shadowed_luma:.4}"
    );
}
