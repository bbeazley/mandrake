use super::*;
use crate::billboard::{BILLBOARD_FLAG_FIRE_ANY, BillboardRenderer};
use crate::pipeline::RenderPipelineConfig;
use mandrake_view::billboard::{
    BILLBOARD_FLAG_INTERFACE_RECT, BILLBOARD_FLAG_REFLECTION, BILLBOARD_FLAG_SUBMERGED,
    BillboardInstance, SpritePassOrder,
};

#[test]
fn fire_wgsl_shaders_parse_cleanly() {
    for (name, src) in [
        ("fire_sprite", FireShading::FIRE_SPRITE_SHADER_SRC),
        (
            "fire_sprite_multi",
            FireShading::FIRE_SPRITE_MULTI_SHADER_SRC,
        ),
        ("fire_embers", FireShading::FIRE_EMBERS_SHADER_SRC),
        ("fire_distort", FireShading::FIRE_DISTORT_SHADER_SRC),
        ("fire_post", FireShading::FIRE_POST_SHADER_SRC),
    ] {
        let module = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("{name} WGSL parse failed: {}", e.emit_to_string(src)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name} WGSL validation failed: {e:?}"));
    }
}

#[test]
fn fire_uniforms_alignment_and_proj_math() {
    assert_eq!(core::mem::size_of::<FireUniforms>(), 32);
    assert_eq!(core::mem::size_of::<FireEmber>(), 48);
    assert_eq!(core::mem::size_of::<FireDistortion>(), 32);
    let u = FireUniforms::new(1.5, 0.5, 360.0);
    let a = u.params[1];
    let b = u.params[2];
    let d_near = b / (a - 0.0);
    assert!((d_near - 0.5).abs() < 1e-4, "d_near={d_near}");
    let d_far = b / (a - 1.0);
    assert!((d_far - 360.0).abs() < 1e-2, "d_far={d_far}");
}

#[test]
fn fire_color_space_contract_matches_scene_constants() {
    let formats = [
        (wgpu::TextureFormat::Rgba8UnormSrgb, false),
        (wgpu::TextureFormat::Bgra8UnormSrgb, false),
        (wgpu::TextureFormat::Rgba8Unorm, true),
        (wgpu::TextureFormat::Bgra8Unorm, true),
        (wgpu::TextureFormat::Rgb10a2Unorm, true),
        (crate::CANVAS_FORMAT, true),
    ];
    for (format, expected_encode) in formats {
        assert_eq!(
            encodes_srgb_for_format(format),
            expected_encode,
            "format={format:?}"
        );
        assert_eq!(
            encodes_srgb_for_format(format),
            !crate::scene_constants(format).is_empty(),
            "FireShading encode_srgb must match scene_constants for {format:?}"
        );
    }
    assert!(!needs_scene_copy(0, false));
    assert!(needs_scene_copy(1, false));
    assert!(needs_scene_copy(0, true));
    assert!(needs_scene_copy(2, true));
}

#[test]
fn fire_hdr_ranges_emit_compact_fire_only_segments() {
    use mandrake_view::billboard::{
        BILLBOARD_FLAG_FIRE_CONTRAIL, BILLBOARD_FLAG_FIRE_EXPLOSION, BILLBOARD_FLAG_FIRE_FLAME,
        BILLBOARD_FLAG_FIRE_SMOKE, BILLBOARD_FLAG_LIGHTNING_GLOW, BILLBOARD_FLAG_MAGIC_GLOW,
    };

    let make = |flags: u32| BillboardInstance {
        flags,
        ..Default::default()
    };
    assert_ne!(BILLBOARD_FLAG_MAGIC_GLOW & BILLBOARD_FLAG_FIRE_ANY, 0);
    assert_ne!(BILLBOARD_FLAG_LIGHTNING_GLOW & BILLBOARD_FLAG_FIRE_ANY, 0);
    assert!(!is_solid_depth_stamp_instance(&make(
        BILLBOARD_FLAG_MAGIC_GLOW
    )));
    assert!(!is_solid_depth_stamp_instance(&make(
        BILLBOARD_FLAG_LIGHTNING_GLOW
    )));

    let billboards = vec![
        make(0),
        make(BILLBOARD_FLAG_FIRE_FLAME),
        make(BILLBOARD_FLAG_FIRE_CONTRAIL),
        make(BILLBOARD_FLAG_FIRE_EXPLOSION),
        make(BILLBOARD_FLAG_FIRE_SMOKE),
        make(BILLBOARD_FLAG_FIRE_FLAME | BILLBOARD_FLAG_REFLECTION),
        make(BILLBOARD_FLAG_MAGIC_GLOW | BILLBOARD_FLAG_REFLECTION),
        make(BILLBOARD_FLAG_LIGHTNING_GLOW | BILLBOARD_FLAG_SUBMERGED),
        make(BILLBOARD_FLAG_FIRE_FLAME | BILLBOARD_FLAG_INTERFACE_RECT),
        make(BILLBOARD_FLAG_MAGIC_GLOW),
        make(BILLBOARD_FLAG_LIGHTNING_GLOW),
        make(0),
        make(BILLBOARD_FLAG_FIRE_CONTRAIL),
    ];
    let mut ranges = Vec::new();
    for_each_fire_range(&billboards, 0..20, |r| ranges.push(r));
    assert_eq!(ranges, vec![1..4, 9..11, 12..13]);

    ranges.clear();
    for_each_fire_range(&billboards, 4..9, |r| ranges.push(r));
    assert!(ranges.is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    loop {
        match future.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(v) => return v,
            std::task::Poll::Pending => std::thread::yield_now(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .ok()?;
    block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Fire Test Device"),
        required_features: wgpu::Features::empty(),
        required_limits: adapter.limits(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1);
    let exp = u32::from((bits >> 10) & 0x1f);
    let mant = u32::from(bits & 0x3ff);
    let out = if exp == 0 {
        if mant == 0 {
            sign << 31
        } else {
            let mut m = mant;
            let mut e: i32 = -14;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3ff;
            (sign << 31) | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        (sign << 31) | (0xff << 23) | (mant << 13)
    } else {
        (sign << 31) | ((exp + 112) << 23) | (mant << 13)
    };
    f32::from_bits(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_texture_bytes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Vec<u8> {
    let (width, height) = (texture.width(), texture.height());
    let pixel = texture.format().block_copy_size(None).unwrap_or(4);
    let row_bytes = (width * pixel) as usize;
    let bytes_per_row = (width * pixel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Fire Test Readback"),
        size: u64::from(bytes_per_row) * u64::from(height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(std::iter::once(encoder.finish()));
    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().unwrap().unwrap();
    let mapped = slice.get_mapped_range().unwrap();
    let mut out = Vec::with_capacity(row_bytes * height as usize);
    for row in mapped.chunks_exact(bytes_per_row as usize) {
        out.extend_from_slice(&row[..row_bytes]);
    }
    drop(mapped);
    staging.unmap();
    out
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fire_gpu_srgb_and_canvas_match_and_depth_bg_caches() {
    let Some((device, queue)) = test_device() else {
        return;
    };
    let size = (64u32, 64u32);
    let srgb_bg = [0.24f32, 0.28, 0.34];
    let srgb_to_lin = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };

    let render_case = |target_format: wgpu::TextureFormat, with_distort: bool| -> Vec<[f32; 3]> {
        let config = RenderPipelineConfig {
            width: size.0,
            height: size.1,
            target_format,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        };
        let terrain = crate::TerrainRenderer::new(&device, &queue, &config);
        let camera = mandrake_view::camera::Camera::default();
        let scene = crate::SceneUniforms::from_camera(&camera, 1.0);
        let center = camera.target;
        terrain.update_uniforms(&queue, &scene);
        let billboards = BillboardRenderer::new(&device, &queue, &config);
        let mut fire = FireShading::new(&device, &config, &billboards);
        assert_eq!(fire.encodes_srgb(), !target_format.is_srgb());
        fire.ensure_targets(&device, &queue, size, Some(target_format));

        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Fire Test Depth"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&Default::default());
        let depth_view_2 = depth_tex.create_view(&Default::default());
        let targets = fire.targets.as_ref().unwrap();
        let bg1 = fire.fire_depth_bind_group(&device, targets, &depth_view);
        let bg1_cached = fire.fire_depth_bind_group(&device, targets, &depth_view);
        assert_eq!(bg1, bg1_cached);
        let bg2 = fire.fire_depth_bind_group(&device, targets, &depth_view_2);
        assert_ne!(bg1, bg2);

        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Fire Test Color"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&Default::default());

        let embers = [FireEmber {
            pos_size: [center[0], center[1], center[2], 1.8],
            color_alpha: [2.8, 0.95, 0.14, 0.9],
            velocity: [0.0, 0.0, 0.0, 1.0],
        }];
        let distortions = if with_distort {
            vec![FireDistortion {
                pos_radius: [center[0], center[1] - 2.0, center[2], 3.5],
                params: [5.0, 4.0, 1.7, 0.0],
            }]
        } else {
            Vec::new()
        };
        fire.update(
            &queue,
            FireUniforms::new(2.25, camera.near, camera.far),
            &embers,
            &distortions,
        );

        let clear = if target_format.is_srgb() {
            wgpu::Color {
                r: f64::from(srgb_to_lin(srgb_bg[0])),
                g: f64::from(srgb_to_lin(srgb_bg[1])),
                b: f64::from(srgb_to_lin(srgb_bg[2])),
                a: 1.0,
            }
        } else {
            wgpu::Color {
                r: f64::from(srgb_bg[0]),
                g: f64::from(srgb_bg[1]),
                b: f64::from(srgb_bg[2]),
                a: 1.0,
            }
        };
        let dummy_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Fire Test Empty Billboards"),
            size: core::mem::size_of::<BillboardInstance>() as u64,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Fire Test Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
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
        }
        let order = SpritePassOrder {
            reflections: 0..0,
            sorted: 0..0,
            overlay: 0..0,
            interface: Vec::new(),
            keys: Vec::new(),
            reflection_keys: Vec::new(),
        };
        fire.encode(
            &device,
            &mut encoder,
            &FireEncodeCtx {
                color_target: &color_view,
                color_texture: Some(&color_tex),
                depth_target: &depth_view,
                scene_bind_group: &terrain.uniform_bind_group,
                billboard_buf: &dummy_buf,
                billboards: &[],
                sprite_order: &order,
            },
            |_range, _f| {},
        );
        queue.submit(std::iter::once(encoder.finish()));

        let raw = read_texture_bytes(&device, &queue, &color_tex);
        if target_format == wgpu::TextureFormat::Rgba16Float {
            raw.as_chunks::<8>()
                .0
                .iter()
                .map(|px| {
                    [
                        f16_to_f32(u16::from_le_bytes([px[0], px[1]])),
                        f16_to_f32(u16::from_le_bytes([px[2], px[3]])),
                        f16_to_f32(u16::from_le_bytes([px[4], px[5]])),
                    ]
                })
                .collect()
        } else {
            raw.as_chunks::<4>()
                .0
                .iter()
                .map(|px| {
                    [
                        f32::from(px[0]) / 255.0,
                        f32::from(px[1]) / 255.0,
                        f32::from(px[2]) / 255.0,
                    ]
                })
                .collect()
        }
    };

    for with_distort in [false, true] {
        let srgb_pixels = render_case(wgpu::TextureFormat::Rgba8UnormSrgb, with_distort);
        let canvas_pixels = render_case(crate::CANVAS_FORMAT, with_distort);
        let mut max_diff = 0.0f32;
        let mut lit_pixels = 0usize;
        for (a, b) in srgb_pixels.iter().zip(canvas_pixels.iter()) {
            if a[0] > srgb_bg[0] + 0.02 {
                lit_pixels += 1;
            }
            for c in 0..3 {
                max_diff = max_diff.max((a[c] - b[c]).abs());
            }
        }
        assert!(
            lit_pixels > 50,
            "expected visible ember + bloom pixels (with_distort={with_distort}, lit={lit_pixels})"
        );
        assert!(
            max_diff < 0.012,
            "8-bit sRGB and Rgba16Float FrameCanvas diverged by {max_diff} (with_distort={with_distort})"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn contrail_flag_emits_softer_hdr_radiance_than_full_flame() {
    use mandrake_view::billboard::{
        BILLBOARD_FLAG_FIRE_CONTRAIL, BILLBOARD_FLAG_FIRE_FLAME, BILLBOARD_FLAG_SCREEN_ALIGNED,
    };

    let Some((device, queue)) = test_device() else {
        return;
    };
    let size = (64u32, 64u32);
    let config = RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba16Float,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let terrain = crate::TerrainRenderer::new(&device, &queue, &config);
    let camera = mandrake_view::camera::Camera::default();
    let scene = crate::SceneUniforms::from_camera(&camera, 1.0);
    let center = camera.target;
    terrain.update_uniforms(&queue, &scene);
    let billboards = BillboardRenderer::new(&device, &queue, &config);
    let hot_img = image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 225, 110, 255]));
    let atlas = crate::create_atlas_from_images(
        &device,
        &queue,
        &billboards.texture_bind_group_layout,
        &[hot_img],
    );

    let measure_energy = |flag: u32| -> f32 {
        let mut fire = FireShading::new(&device, &config, &billboards);
        fire.ensure_targets(&device, &queue, size, Some(config.target_format));
        fire.update(
            &queue,
            FireUniforms::new(1.0, camera.near, camera.far),
            &[],
            &[],
        );
        let mut sprite = atlas
            .create_instance_with_world_size(0, center, [1.6, 1.6], false)
            .expect("frame 0");
        sprite.flags |= BILLBOARD_FLAG_SCREEN_ALIGNED | flag;
        sprite.anchor = [0.5, 0.5];
        let instances = [sprite];
        let inst_buf = BillboardRenderer::create_instance_buffer(&device, &instances);

        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Contrail Test Depth"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&Default::default());
        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Contrail Test Color"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Contrail Test Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &color_view,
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
        }
        let order = SpritePassOrder {
            reflections: 0..0,
            sorted: 0..1,
            overlay: 0..0,
            interface: Vec::new(),
            keys: vec![0.0],
            reflection_keys: Vec::new(),
        };
        fire.encode(
            &device,
            &mut encoder,
            &FireEncodeCtx {
                color_target: &color_view,
                color_texture: Some(&color_tex),
                depth_target: &depth_view,
                scene_bind_group: &terrain.uniform_bind_group,
                billboard_buf: &inst_buf,
                billboards: &instances,
                sprite_order: &order,
            },
            |range, draw| draw(&atlas.bind_group, range),
        );
        queue.submit(std::iter::once(encoder.finish()));

        let raw = read_texture_bytes(&device, &queue, &color_tex);
        raw.as_chunks::<8>()
            .0
            .iter()
            .map(|px| {
                f16_to_f32(u16::from_le_bytes([px[0], px[1]]))
                    + f16_to_f32(u16::from_le_bytes([px[2], px[3]]))
                    + f16_to_f32(u16::from_le_bytes([px[4], px[5]]))
            })
            .sum()
    };

    let flame_energy = measure_energy(BILLBOARD_FLAG_FIRE_FLAME);
    let contrail_energy = measure_energy(BILLBOARD_FLAG_FIRE_CONTRAIL);
    assert!(
        contrail_energy > 20.0,
        "contrail should remain clearly visible: {contrail_energy}"
    );
    assert!(
        contrail_energy < flame_energy * 0.92,
        "contrail HDR + bloom energy ({contrail_energy}) should be softer than full flame ({flame_energy})"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn magic_and_lightning_glow_preserve_cool_hue_without_orange_shift() {
    use mandrake_view::billboard::{
        BILLBOARD_FLAG_FIRE_EXPLOSION, BILLBOARD_FLAG_FIRE_FLAME, BILLBOARD_FLAG_LIGHTNING_GLOW,
        BILLBOARD_FLAG_MAGIC_GLOW, BILLBOARD_FLAG_SCREEN_ALIGNED,
    };

    let Some((device, queue)) = test_device() else {
        return;
    };
    let size = (64u32, 64u32);
    let config = RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba16Float,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let terrain = crate::TerrainRenderer::new(&device, &queue, &config);
    let camera = mandrake_view::camera::Camera::default();
    let scene = crate::SceneUniforms::from_camera(&camera, 1.0);
    let center = camera.target;
    terrain.update_uniforms(&queue, &scene);
    let billboards = BillboardRenderer::new(&device, &queue, &config);

    let measure_rgb = |rgba: [u8; 4], flag: u32| -> [f32; 3] {
        let img = image::RgbaImage::from_pixel(16, 16, image::Rgba(rgba));
        let atlas = crate::create_atlas_from_images(
            &device,
            &queue,
            &billboards.texture_bind_group_layout,
            &[img],
        );
        let mut fire = FireShading::new(&device, &config, &billboards);
        fire.ensure_targets(&device, &queue, size, Some(config.target_format));
        fire.update(
            &queue,
            FireUniforms::new(1.0, camera.near, camera.far),
            &[],
            &[],
        );
        let mut sprite = atlas
            .create_instance_with_world_size(0, center, [1.6, 1.6], false)
            .expect("frame 0");
        sprite.flags |= BILLBOARD_FLAG_SCREEN_ALIGNED | flag;
        sprite.anchor = [0.5, 0.5];
        let instances = [sprite];
        let inst_buf = BillboardRenderer::create_instance_buffer(&device, &instances);

        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Magic Glow Test Depth"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&Default::default());
        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Magic Glow Test Color"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Magic Glow Test Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &color_view,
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
        }
        let order = SpritePassOrder {
            reflections: 0..0,
            sorted: 0..1,
            overlay: 0..0,
            interface: Vec::new(),
            keys: vec![0.0],
            reflection_keys: Vec::new(),
        };
        fire.encode(
            &device,
            &mut encoder,
            &FireEncodeCtx {
                color_target: &color_view,
                color_texture: Some(&color_tex),
                depth_target: &depth_view,
                scene_bind_group: &terrain.uniform_bind_group,
                billboard_buf: &inst_buf,
                billboards: &instances,
                sprite_order: &order,
            },
            |range, draw| draw(&atlas.bind_group, range),
        );
        queue.submit(std::iter::once(encoder.finish()));

        let raw = read_texture_bytes(&device, &queue, &color_tex);
        let mut sum = [0.0f32; 3];
        for px in raw.as_chunks::<8>().0 {
            sum[0] += f16_to_f32(u16::from_le_bytes([px[0], px[1]]));
            sum[1] += f16_to_f32(u16::from_le_bytes([px[2], px[3]]));
            sum[2] += f16_to_f32(u16::from_le_bytes([px[4], px[5]]));
        }
        sum
    };

    let blue_magic = measure_rgb([70, 185, 255, 255], BILLBOARD_FLAG_MAGIC_GLOW);
    let blue_as_flame = measure_rgb([70, 185, 255, 255], BILLBOARD_FLAG_FIRE_FLAME);
    assert!(
        blue_magic[2] > blue_magic[0] * 1.4,
        "blue MagicGlow must stay strongly blue-dominant, got {blue_magic:?}"
    );
    assert!(
        blue_magic[2] > blue_as_flame[2] * 1.15,
        "blue MagicGlow ({blue_magic:?}) should emit stronger blue HDR bloom than Flame ({blue_as_flame:?})"
    );

    let violet_magic = measure_rgb([175, 95, 255, 255], BILLBOARD_FLAG_MAGIC_GLOW);
    assert!(
        violet_magic[2] > violet_magic[0] && violet_magic[2] > violet_magic[1] * 1.2,
        "violet MagicGlow must preserve violet hue, got {violet_magic:?}"
    );

    let blue_lightning = measure_rgb([100, 200, 255, 255], BILLBOARD_FLAG_LIGHTNING_GLOW);
    assert!(
        blue_lightning[2] > blue_lightning[0] * 1.25,
        "electric-blue LightningGlow must stay blue-dominant, got {blue_lightning:?}"
    );
    assert!(
        blue_lightning[2] > 20.0,
        "LightningGlow must produce visible HDR energy, got {blue_lightning:?}"
    );

    let warm_explosion = measure_rgb([255, 160, 50, 255], BILLBOARD_FLAG_FIRE_EXPLOSION);
    assert!(
        warm_explosion[0] > warm_explosion[2] * 1.5,
        "warm FireExplosion must retain its warm red-orange energy, got {warm_explosion:?}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fire_embers_preserve_cool_hue_and_keep_warm_embers_warm() {
    let Some((device, queue)) = test_device() else {
        return;
    };
    let size = (64u32, 64u32);
    let config = RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba16Float,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let terrain = crate::TerrainRenderer::new(&device, &queue, &config);
    let camera = mandrake_view::camera::Camera::default();
    let scene = crate::SceneUniforms::from_camera(&camera, 1.0);
    let center = camera.target;
    terrain.update_uniforms(&queue, &scene);
    let billboards = BillboardRenderer::new(&device, &queue, &config);

    let render_ember = |color: [f32; 3]| -> ([f32; 3], [f32; 3]) {
        let mut fire = FireShading::new(&device, &config, &billboards);
        fire.ensure_targets(&device, &queue, size, Some(config.target_format));
        let embers = [FireEmber {
            pos_size: [center[0], center[1], center[2], 1.8],
            color_alpha: [color[0], color[1], color[2], 0.95],
            velocity: [0.0, 0.0, 0.0, 1.0],
        }];
        fire.update(
            &queue,
            FireUniforms::new(1.0, camera.near, camera.far),
            &embers,
            &[],
        );
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Ember Hue Test Depth"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&Default::default());
        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Ember Hue Test Color"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&Default::default());
        let dummy_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Ember Hue Empty Billboards"),
            size: core::mem::size_of::<BillboardInstance>() as u64,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Ember Hue Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &color_view,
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
        }
        let order = SpritePassOrder {
            reflections: 0..0,
            sorted: 0..0,
            overlay: 0..0,
            interface: Vec::new(),
            keys: Vec::new(),
            reflection_keys: Vec::new(),
        };
        fire.encode(
            &device,
            &mut encoder,
            &FireEncodeCtx {
                color_target: &color_view,
                color_texture: Some(&color_tex),
                depth_target: &depth_view,
                scene_bind_group: &terrain.uniform_bind_group,
                billboard_buf: &dummy_buf,
                billboards: &[],
                sprite_order: &order,
            },
            |_range, _draw| {},
        );
        queue.submit(std::iter::once(encoder.finish()));

        let raw = read_texture_bytes(&device, &queue, &color_tex);
        let mut sum = [0.0f32; 3];
        let center_idx = ((size.1 / 2) * size.0 + (size.0 / 2)) as usize;
        let mut center_rgb = [0.0f32; 3];
        for (idx, px) in raw.as_chunks::<8>().0.iter().enumerate() {
            let rgb = [
                f16_to_f32(u16::from_le_bytes([px[0], px[1]])),
                f16_to_f32(u16::from_le_bytes([px[2], px[3]])),
                f16_to_f32(u16::from_le_bytes([px[4], px[5]])),
            ];
            sum[0] += rgb[0];
            sum[1] += rgb[1];
            sum[2] += rgb[2];
            if idx == center_idx {
                center_rgb = rgb;
            }
        }
        (sum, center_rgb)
    };

    let (cyan_sum, cyan_center) = render_ember([0.45, 1.55, 3.20]);
    assert!(
        cyan_sum[2] > 20.0 && cyan_sum[2] > cyan_sum[0] * 1.4,
        "electric cyan ember must stay blue-dominant, got sum={cyan_sum:?}"
    );
    assert!(
        cyan_center[2] > cyan_center[0],
        "electric cyan ember hot core must not shift orange, got center={cyan_center:?}"
    );

    let (violet_sum, _) = render_ember([1.65, 0.75, 3.10]);
    assert!(
        violet_sum[2] > violet_sum[0] && violet_sum[2] > violet_sum[1] * 1.2,
        "violet ember must preserve violet hue, got sum={violet_sum:?}"
    );

    let (warm_sum, warm_center) = render_ember([3.20, 1.05, 0.12]);
    assert!(
        warm_sum[0] > warm_sum[2] * 1.8 && warm_center[0] > warm_center[2],
        "warm fire ember must remain warm orange-yellow, got sum={warm_sum:?}, center={warm_center:?}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fire_distortion_shockwave_emits_radial_ring_while_heat_haze_stays_vertical_plume() {
    let Some((device, queue)) = test_device() else {
        return;
    };
    let size = (128u32, 128u32);
    let config = RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba16Float,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let terrain = crate::TerrainRenderer::new(&device, &queue, &config);
    let camera = mandrake_view::camera::Camera::default();
    let scene = crate::SceneUniforms::from_camera(&camera, 1.0);
    let center = camera.target;
    terrain.update_uniforms(&queue, &scene);
    let billboards = BillboardRenderer::new(&device, &queue, &config);

    let sample_distort_field = |distort: FireDistortion| -> (u32, u32, Vec<[f32; 2]>) {
        let mut fire = FireShading::new(&device, &config, &billboards);
        fire.ensure_targets(&device, &queue, size, Some(config.target_format));
        fire.update(
            &queue,
            FireUniforms::new(2.25, camera.near, camera.far),
            &[],
            &[distort],
        );
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Distort Test Depth"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&Default::default());
        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Distort Test Color"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&Default::default());
        let dummy_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Distort Empty Billboards"),
            size: core::mem::size_of::<BillboardInstance>() as u64,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Distort Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &color_view,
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
        }
        let order = SpritePassOrder {
            reflections: 0..0,
            sorted: 0..0,
            overlay: 0..0,
            interface: Vec::new(),
            keys: Vec::new(),
            reflection_keys: Vec::new(),
        };
        fire.encode(
            &device,
            &mut encoder,
            &FireEncodeCtx {
                color_target: &color_view,
                color_texture: Some(&color_tex),
                depth_target: &depth_view,
                scene_bind_group: &terrain.uniform_bind_group,
                billboard_buf: &dummy_buf,
                billboards: &[],
                sprite_order: &order,
            },
            |_range, _draw| {},
        );
        queue.submit(std::iter::once(encoder.finish()));

        let distort_tex = &fire.targets.as_ref().unwrap()._distort_texture;
        let raw = read_texture_bytes(&device, &queue, distort_tex);
        let pixels = raw
            .as_chunks::<8>()
            .0
            .iter()
            .map(|px| {
                [
                    f16_to_f32(u16::from_le_bytes([px[0], px[1]])),
                    f16_to_f32(u16::from_le_bytes([px[2], px[3]])),
                ]
            })
            .collect();
        (distort_tex.width(), distort_tex.height(), pixels)
    };

    let (dw, dh, early) = sample_distort_field(FireDistortion {
        pos_radius: [center[0], center[1], center[2], 6.0],
        params: [6.0, 4.5, 1.0, 0.30],
    });
    let (_, _, mid) = sample_distort_field(FireDistortion {
        pos_radius: [center[0], center[1], center[2], 6.0],
        params: [6.0, 4.5, 1.0, 0.60],
    });

    let cx = dw / 2;
    let cy = dh / 2;
    let at = |buf: &[[f32; 2]], x: u32, y: u32| buf[(y * dw + x) as usize];

    let center_v = at(&mid, cx, cy);
    assert!(
        center_v[0].abs() < 0.05 && center_v[1].abs() < 0.05,
        "shockwave center must have near-zero offset, got {center_v:?}"
    );
    assert_eq!(at(&mid, 0, 0), [0.0, 0.0], "corners must be clipped");

    let right_peak = (cx + 1..dw)
        .map(|x| (x - cx, at(&mid, x, cy)))
        .max_by(|a, b| a.1[0].partial_cmp(&b.1[0]).unwrap())
        .unwrap();
    let left_peak = (0..cx)
        .map(|x| (cx - x, at(&mid, x, cy)))
        .min_by(|a, b| a.1[0].partial_cmp(&b.1[0]).unwrap())
        .unwrap();
    let top_peak = (0..cy)
        .map(|y| (cy - y, at(&mid, cx, y)))
        .min_by(|a, b| a.1[1].partial_cmp(&b.1[1]).unwrap())
        .unwrap();
    let bottom_peak = (cy + 1..dh)
        .map(|y| (y - cy, at(&mid, cx, y)))
        .max_by(|a, b| a.1[1].partial_cmp(&b.1[1]).unwrap())
        .unwrap();

    assert!(
        right_peak.1[0] > 0.5 && right_peak.1[1].abs() < right_peak.1[0] * 0.35,
        "right ring crest must point +X, got {right_peak:?}"
    );
    assert!(
        left_peak.1[0] < -0.5 && left_peak.1[1].abs() < left_peak.1[0].abs() * 0.35,
        "left ring crest must point -X, got {left_peak:?}"
    );
    assert!(
        top_peak.1[1] < -0.5 && top_peak.1[0].abs() < top_peak.1[1].abs() * 0.35,
        "top ring crest must point -Y (screen up), got {top_peak:?}"
    );
    assert!(
        bottom_peak.1[1] > 0.5 && bottom_peak.1[0].abs() < bottom_peak.1[1] * 0.35,
        "bottom ring crest must point +Y (screen down), got {bottom_peak:?}"
    );

    let early_right_r = (cx + 1..dw)
        .map(|x| (x - cx, at(&early, x, cy)[0]))
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
        .unwrap()
        .0;
    assert!(
        right_peak.0 > early_right_r,
        "shockwave ring radius must expand as progress increases ({early_right_r} -> {})",
        right_peak.0
    );

    let (_, _, plume) = sample_distort_field(FireDistortion {
        pos_radius: [center[0], center[1], center[2], 3.5],
        params: [5.0, 4.0, 1.7, 0.0],
    });
    let upper_energy: f32 = (0..cy)
        .flat_map(|y| (0..dw).map(move |x| (x, y)))
        .map(|(x, y)| {
            let v = at(&plume, x, y);
            v[0].abs() + v[1].abs()
        })
        .sum();
    let lower_energy: f32 = (cy + 2..dh)
        .flat_map(|y| (0..dw).map(move |x| (x, y)))
        .map(|(x, y)| {
            let v = at(&plume, x, y);
            v[0].abs() + v[1].abs()
        })
        .sum();
    assert!(
        upper_energy > 5.0 && lower_energy < 1.0e-3,
        "params.w == 0.0 must preserve rising heat-haze plume above anchor (upper={upper_energy}, lower={lower_energy})"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ember_over_faint_fire_sprite_fringe_does_not_crush_to_dark_halo() {
    use mandrake_view::billboard::{BILLBOARD_FLAG_FIRE_FLAME, BILLBOARD_FLAG_SCREEN_ALIGNED};

    let Some((device, queue)) = test_device() else {
        return;
    };
    let size = (64u32, 64u32);
    let config = RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba16Float,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let terrain = crate::TerrainRenderer::new(&device, &queue, &config);
    let camera = mandrake_view::camera::Camera::default();
    let scene = crate::SceneUniforms::from_camera(&camera, 1.0);
    let center = camera.target;
    terrain.update_uniforms(&queue, &scene);
    let billboards = BillboardRenderer::new(&device, &queue, &config);
    let faint_img = image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 160, 40, 255]));
    let atlas = crate::create_atlas_from_images(
        &device,
        &queue,
        &billboards.texture_bind_group_layout,
        &[faint_img],
    );

    let render_center = |with_faint_sprite: bool| -> [f32; 3] {
        let mut fire = FireShading::new(&device, &config, &billboards);
        fire.ensure_targets(&device, &queue, size, Some(config.target_format));
        let embers = [FireEmber {
            pos_size: [center[0], center[1], center[2], 1.8],
            color_alpha: [2.6, 0.95, 0.16, 0.95],
            velocity: [0.0, 0.0, 0.0, 1.0],
        }];
        fire.update(
            &queue,
            FireUniforms::new(1.0, camera.near, camera.far),
            &embers,
            &[],
        );
        let mut instances = Vec::new();
        if with_faint_sprite {
            let mut sprite = atlas
                .create_instance_with_world_size(0, center, [3.0, 3.0], false)
                .expect("frame 0");
            sprite.flags |= BILLBOARD_FLAG_SCREEN_ALIGNED | BILLBOARD_FLAG_FIRE_FLAME;
            sprite.anchor = [0.5, 0.5];
            sprite.tint = [1.0, 1.0, 1.0, 0.03];
            instances.push(sprite);
        }
        let inst_buf = if instances.is_empty() {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Empty Billboards"),
                size: core::mem::size_of::<BillboardInstance>() as u64,
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: false,
            })
        } else {
            BillboardRenderer::create_instance_buffer(&device, &instances)
        };
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Fringe Test Depth"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&Default::default());
        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Fringe Test Color"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Fringe Test Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &color_view,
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
        }
        let order = SpritePassOrder {
            reflections: 0..0,
            sorted: 0..instances.len() as u32,
            overlay: 0..0,
            interface: Vec::new(),
            keys: vec![0.0; instances.len()],
            reflection_keys: Vec::new(),
        };
        fire.encode(
            &device,
            &mut encoder,
            &FireEncodeCtx {
                color_target: &color_view,
                color_texture: Some(&color_tex),
                depth_target: &depth_view,
                scene_bind_group: &terrain.uniform_bind_group,
                billboard_buf: &inst_buf,
                billboards: &instances,
                sprite_order: &order,
            },
            |range, draw| draw(&atlas.bind_group, range),
        );
        queue.submit(std::iter::once(encoder.finish()));

        let raw = read_texture_bytes(&device, &queue, &color_tex);
        let idx = (((size.1 / 2) * size.0 + (size.0 / 2)) * 8) as usize;
        [
            f16_to_f32(u16::from_le_bytes([raw[idx], raw[idx + 1]])),
            f16_to_f32(u16::from_le_bytes([raw[idx + 2], raw[idx + 3]])),
            f16_to_f32(u16::from_le_bytes([raw[idx + 4], raw[idx + 5]])),
        ]
    };

    let ember_only = render_center(false);
    let ember_over_fringe = render_center(true);
    assert!(
        ember_over_fringe[0] > ember_only[0] * 0.85,
        "ember over faint sprite fringe must stay bright (no dark cutout): fringe={ember_over_fringe:?} alone={ember_only:?}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn distortion_only_frame_skips_bloom_and_avoids_stale_fire_leak() {
    let Some((device, queue)) = test_device() else {
        return;
    };
    let size = (64u32, 64u32);
    let config = RenderPipelineConfig {
        width: size.0,
        height: size.1,
        target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let terrain = crate::TerrainRenderer::new(&device, &queue, &config);
    let camera = mandrake_view::camera::Camera::default();
    let scene = crate::SceneUniforms::from_camera(&camera, 1.0);
    let center = camera.target;
    terrain.update_uniforms(&queue, &scene);
    let billboards = BillboardRenderer::new(&device, &queue, &config);
    let mut fire = FireShading::new(&device, &config, &billboards);
    fire.ensure_targets(&device, &queue, size, Some(config.target_format));

    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Distort Skip Depth"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&Default::default());
    let color_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Distort Skip Color"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: config.target_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let color_view = color_tex.create_view(&Default::default());
    let dummy_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Distort Skip Empty Billboards"),
        size: core::mem::size_of::<BillboardInstance>() as u64,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
    let order = SpritePassOrder {
        reflections: 0..0,
        sorted: 0..0,
        overlay: 0..0,
        interface: Vec::new(),
        keys: Vec::new(),
        reflection_keys: Vec::new(),
    };

    let embers = [FireEmber {
        pos_size: [center[0], center[1], center[2], 2.0],
        color_alpha: [3.2, 1.2, 0.2, 0.95],
        velocity: [0.0, 0.0, 0.0, 1.0],
    }];
    fire.update(
        &queue,
        FireUniforms::new(1.0, camera.near, camera.far),
        &embers,
        &[],
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Frame 1 Clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                depth_slice: None,
                view: &color_view,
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
    }
    fire.encode(
        &device,
        &mut encoder,
        &FireEncodeCtx {
            color_target: &color_view,
            color_texture: Some(&color_tex),
            depth_target: &depth_view,
            scene_bind_group: &terrain.uniform_bind_group,
            billboard_buf: &dummy_buf,
            billboards: &[],
            sprite_order: &order,
        },
        |_range, _draw| {},
    );
    queue.submit(std::iter::once(encoder.finish()));

    let bloom_after_frame1 = read_texture_bytes(
        &device,
        &queue,
        &fire.targets.as_ref().unwrap()._bloom_textures[0],
    );
    assert!(
        bloom_after_frame1.iter().any(|&b| b != 0),
        "frame 1 ember must populate bloom mip 0"
    );

    let shockwave = [FireDistortion {
        pos_radius: [center[0], center[1], center[2], 6.0],
        params: [6.0, 5.0, 1.0, 0.45],
    }];
    fire.update(
        &queue,
        FireUniforms::new(1.2, camera.near, camera.far),
        &[],
        &shockwave,
    );

    let mut stripes = vec![0u8; (size.0 * size.1 * 4) as usize];
    for y in 0..size.1 {
        for x in 0..size.0 {
            let idx = ((y * size.0 + x) * 4) as usize;
            let v = if ((x / 4) + (y / 4)) % 2 == 0 {
                40u8
            } else {
                140u8
            };
            stripes[idx] = v;
            stripes[idx + 1] = v;
            stripes[idx + 2] = v;
            stripes[idx + 3] = 255;
        }
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &color_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &stripes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.0 * 4),
            rows_per_image: Some(size.1),
        },
        wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    fire.encode(
        &device,
        &mut encoder,
        &FireEncodeCtx {
            color_target: &color_view,
            color_texture: Some(&color_tex),
            depth_target: &depth_view,
            scene_bind_group: &terrain.uniform_bind_group,
            billboard_buf: &dummy_buf,
            billboards: &[],
            sprite_order: &order,
        },
        |_range, _draw| {},
    );
    queue.submit(std::iter::once(encoder.finish()));

    let bloom_after_frame2 = read_texture_bytes(
        &device,
        &queue,
        &fire.targets.as_ref().unwrap()._bloom_textures[0],
    );
    assert_eq!(
        bloom_after_frame1, bloom_after_frame2,
        "distortion-only frame must skip Dual-Kawase bloom passes"
    );

    let warped = read_texture_bytes(&device, &queue, &color_tex);
    let changed_pixels = warped
        .as_chunks::<4>()
        .0
        .iter()
        .zip(stripes.as_chunks::<4>().0.iter())
        .filter(|(a, b)| a[0].abs_diff(b[0]) > 10)
        .count();
    assert!(
        changed_pixels > 20,
        "distortion-only frame must still warp background pixels (changed={changed_pixels})"
    );
    let max_channel = warped
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| px[0].max(px[1]).max(px[2]))
        .max()
        .unwrap_or(0);
    assert!(
        max_channel <= 145,
        "stale fire/bloom from frame 1 leaked into distortion-only frame 2 (max_channel={max_channel})"
    );
}
