use crate::app::view_settings::ViewSettings;
use crate::args::Args;
use crate::headless_render::{Offscreen, headless_device};
use crate::object_history::FRACTION_ONE;
use crate::tfl_game::TflReplay;
use crate::tfl_hud::{TflHud, TflHudSetup};
use crate::tfl_map::TflMap;
use mandrake_render::{BillboardRenderer, RenderPipelineConfig};
use mandrake_view::camera::Camera;
use std::path::Path;
use tracing::info;

use super::scene::*;

pub(super) fn run_tfl_headless(
    args: &Args,
    game_dir: &Path,
    map: &TflMap,
    out: &Path,
) -> anyhow::Result<()> {
    let mut replay = TflReplay::new(game_dir, map);
    if let Some(r) = replay.as_mut() {
        r.run(args.ticks);
        println!("TFL film frame at {}", r.status());
    }
    let camera = start_camera(map, args);
    let mut hud = mandrake_tag::tag_files::open_tfl_tags(game_dir)
        .ok()
        .map(|archive| TflHud::new(archive, TflHudSetup::of_map(map)));
    if let Some(h) = hud.as_mut() {
        h.set_status_bar(crate::interface_config::load(args.conf.as_deref(), true).status_bar);
        let mut view = replay
            .as_ref()
            .and_then(|r| Some(crate::world_view::tfl::interface_view(r.sim()?, r.tick())))
            .unwrap_or_default();
        let tick = view.tick;
        view.tick = 0;
        h.update(&view);
        view.tick = tick;
        h.update(&view);
        if args.key_bindings {
            let controls = crate::controls::tfl::load(args.conf.as_deref()).0;
            h.set_key_bindings(Some(&controls));
            for row in h.key_rows().unwrap_or_default() {
                info!(
                    "Key binding: {:?} {:?}",
                    String::from_utf8_lossy(&row.action),
                    String::from_utf8_lossy(&row.key)
                );
            }
        }
    }
    render_tfl_frame(map, replay.as_ref(), &camera, args, out, hud.as_mut())?;
    info!(
        "TFL frame of {} ('{}', mesh {}) written to {}",
        map.film
            .as_ref()
            .map_or_else(|| "no film".to_string(), |f| format!("film '{}'", f.name)),
        map.mesh_name,
        map.mesh.mesh_id,
        out.display()
    );
    Ok(())
}

pub(crate) fn render_tfl_frame(
    map: &TflMap,
    replay: Option<&TflReplay>,
    camera: &Camera,
    args: &Args,
    output_path: &Path,
    hud: Option<&mut TflHud>,
) -> anyhow::Result<()> {
    let camera = &crate::screenshot::frame_camera(camera);
    let (width, height) = (args.width, args.height);
    pollster::block_on(async {
        let (device, queue) = headless_device("TFL Headless Device").await?;
        let config = RenderPipelineConfig {
            width,
            height,
            target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        };
        let interface_format = BillboardRenderer::interface_view_format(config.target_format);
        let mut scene = TflScene::new(&device, &queue, &config, interface_format, map, replay);
        scene.set_look(TflLook::new(args, map, &ViewSettings::of(args), true));
        let controls = args.caps_lock.then(|| headless_tfl_controls(args));
        let caps_lock = controls
            .as_ref()
            .map(|c| crate::interface_state::caps_lock_mode(c.options.caps_lock));
        if args.hover.is_some() || caps_lock.is_some() {
            let sim = replay.and_then(TflReplay::sim);
            let hovered = args.hover.as_deref().and_then(|h| {
                let &[x, y] = h else {
                    return None;
                };
                let world = super::game_scene::drawn_world(replay, FRACTION_ONE);
                let view = crate::tfl_input::View {
                    camera,
                    size: (width, height),
                    mesh: &map.mesh,
                    world: &world,
                    models: None,
                };
                let hovered = crate::tfl_input::monster_under(&view, (x as i32, y as i32));
                println!("TFL hover at ({x}, {y}): monster {hovered:?}");
                hovered
            });
            let markers = super::game_scene::tfl_markers(None, sim, &[], hovered, caps_lock);
            if caps_lock.is_some() {
                println!(
                    "TFL Caps Lock {caps_lock:?}: {} framed",
                    markers.framed.len()
                );
            }
            scene.set_markers(hud.as_deref().and_then(TflHud::interface_colors), markers);
        }
        scene.prepare(&device, &queue, map, replay, camera, FRACTION_ONE);
        let outline = scene.view_outline(camera, (width, height));
        let target = Offscreen::new(&device, (width, height), interface_format);
        let mut scene_scale = None;
        let scaled = mandrake_render::SceneScaleTarget::ensure(
            &mut scene_scale,
            &device,
            (width, height),
            args.resolution_scale,
            config.target_format,
            interface_format,
        );
        let scene_size = scaled.map_or((width, height), mandrake_render::SceneScaleTarget::size);
        let world_targets = match scaled {
            Some(s) => crate::render_passes::WorldTargets {
                color: s.color_view(),
                interface: s.interface_view(),
                depth: s.depth_view(),
                color_texture: Some(s.color_texture()),
            },
            None => target.views(),
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("TFL Render Encoder"),
        });
        scene.encode(
            &device,
            &queue,
            &mut encoder,
            &world_targets,
            scene_size,
            camera,
        );
        if let Some(s) = scaled {
            s.blit(&mut encoder, &target.color);
        }
        let mut pixels = target.read(&device, &queue, encoder)?;
        if let Some(hud) = hud {
            if let Some(controls) = controls.as_ref() {
                hud.set_held_keys(controls, &Default::default(), true);
            }
            let mut frame = mandrake_tag::font::Bitmap32::new(width as i32, height as i32, 0);
            for (p, c) in frame.pixels.iter_mut().zip(pixels.as_chunks::<4>().0) {
                *p = 0xff00_0000 | u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2]);
            }
            hud.compose(&mut frame, Some(&outline), 0);
            pixels = frame.to_rgba();
        }
        image::save_buffer(
            output_path,
            &pixels,
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )?;
        anyhow::Ok(())
    })
}

pub(super) fn capture_tfl_video(
    map: &TflMap,
    game_dir: &Path,
    args: &Args,
    spec: &crate::video_capture::CaptureSpec,
) -> anyhow::Result<()> {
    let view = ViewSettings::of(args);
    crate::sprite_interp::install(view.sprite_interpolation);

    let mut replay = TflReplay::new(game_dir, map);
    if let Some(r) = replay.as_mut()
        && spec.range.start > 0
    {
        r.run(spec.range.start);
    }

    let camera = crate::screenshot::frame_camera(&start_camera(map, args));
    let (width, height) = (args.width, args.height);

    let mut hud = mandrake_tag::tag_files::open_tfl_tags(game_dir)
        .ok()
        .map(|archive| TflHud::new(archive, TflHudSetup::of_map(map)));
    let controls = args.caps_lock.then(|| headless_tfl_controls(args));
    if let Some(h) = hud.as_mut() {
        h.set_status_bar(crate::interface_config::load(args.conf.as_deref(), true).status_bar);
        let mut iface_view = replay
            .as_ref()
            .and_then(|r| Some(crate::world_view::tfl::interface_view(r.sim()?, r.tick())))
            .unwrap_or_default();
        let tick = iface_view.tick;
        iface_view.tick = 0;
        h.update(&iface_view);
        iface_view.tick = tick;
        h.update(&iface_view);
        if args.key_bindings {
            let kb_controls = crate::controls::tfl::load(args.conf.as_deref()).0;
            h.set_key_bindings(Some(&kb_controls));
        }
        if let Some(c) = controls.as_ref() {
            h.set_held_keys(c, &Default::default(), true);
        }
    }

    let started = std::time::Instant::now();
    pollster::block_on(async {
        let (device, queue) = headless_device("TFL Headless Video Device").await?;
        let config = RenderPipelineConfig {
            width,
            height,
            target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        };
        let interface_format = BillboardRenderer::interface_view_format(config.target_format);
        let mut scene = TflScene::new(
            &device,
            &queue,
            &config,
            interface_format,
            map,
            replay.as_ref(),
        );
        scene.set_look(TflLook::new(args, map, &view, true));
        scene.set_glide(spec.fps > crate::video_capture::SIM_TICKS_PER_SECOND);

        let caps_lock = controls
            .as_ref()
            .map(|c| crate::interface_state::caps_lock_mode(c.options.caps_lock));

        let target = Offscreen::new(&device, (width, height), interface_format);
        let mut scene_scale = None;
        let scaled = mandrake_render::SceneScaleTarget::ensure(
            &mut scene_scale,
            &device,
            (width, height),
            args.resolution_scale,
            config.target_format,
            interface_format,
        );
        let scene_size = scaled.map_or((width, height), mandrake_render::SceneScaleTarget::size);
        let staging = target.create_staging_buffer(&device);
        let mut frame_buf: Vec<u8> = Vec::new();
        let mut hud_bitmap = hud
            .as_ref()
            .map(|_| mandrake_tag::font::Bitmap32::new(width as i32, height as i32, 0));

        let mut ffmpeg =
            crate::video_capture::FfmpegPipe::spawn(width, height, spec.fps, &spec.output)?;
        info!(
            "Capturing TFL ticks {}..={} at {} fps ({} frames, {}x{}) -> {}",
            spec.range.start,
            spec.range.end,
            spec.fps,
            spec.total_frames(),
            width,
            height,
            spec.output.display()
        );

        for sim_tick in spec.range.start..=spec.range.end {
            if sim_tick > spec.range.start {
                if let Some(r) = replay.as_mut() {
                    r.run(1);
                }
                if let Some(h) = hud.as_mut() {
                    let iface_view = replay
                        .as_ref()
                        .and_then(|r| {
                            Some(crate::world_view::tfl::interface_view(r.sim()?, r.tick()))
                        })
                        .unwrap_or_default();
                    h.update(&iface_view);
                }
            }
            if args.hover.is_some() || caps_lock.is_some() {
                let sim = replay.as_ref().and_then(TflReplay::sim);
                let hovered = args.hover.as_deref().and_then(|h| {
                    let &[x, y] = h else {
                        return None;
                    };
                    let world = super::game_scene::drawn_world(replay.as_ref(), FRACTION_ONE);
                    let view = crate::tfl_input::View {
                        camera: &camera,
                        size: (width, height),
                        mesh: &map.mesh,
                        world: &world,
                        models: None,
                    };
                    crate::tfl_input::monster_under(&view, (x as i32, y as i32))
                });
                let markers = super::game_scene::tfl_markers(None, sim, &[], hovered, caps_lock);
                scene.set_markers(hud.as_ref().and_then(TflHud::interface_colors), markers);
            }

            for sub in spec.frames_for_tick(sim_tick) {
                let fraction = if spec.fps == crate::video_capture::SIM_TICKS_PER_SECOND {
                    FRACTION_ONE
                } else {
                    crate::object_history::frame_fraction(sub.render_fraction)
                };
                scene.set_capture_clock(
                    sub.fog_seconds(args.fog_time, spec.fps),
                    sub.wall_seconds,
                    sub.dt_seconds,
                    sub.frame_index == 0,
                );
                scene.prepare(&device, &queue, map, replay.as_ref(), &camera, fraction);
                let outline = scene.view_outline(&camera, (width, height));
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("TFL Video Render Encoder"),
                });
                let world_targets = match scaled {
                    Some(s) => crate::render_passes::WorldTargets {
                        color: s.color_view(),
                        interface: s.interface_view(),
                        depth: s.depth_view(),
                        color_texture: Some(s.color_texture()),
                    },
                    None => target.views(),
                };
                scene.encode(
                    &device,
                    &queue,
                    &mut encoder,
                    &world_targets,
                    scene_size,
                    &camera,
                );
                if let Some(s) = scaled {
                    s.blit(&mut encoder, &target.color);
                }
                target.read_into(&device, &queue, encoder, &staging, &mut frame_buf)?;
                if let (Some(h), Some(bmp)) = (hud.as_mut(), hud_bitmap.as_mut()) {
                    for (p, c) in bmp.pixels.iter_mut().zip(frame_buf.as_chunks::<4>().0) {
                        *p = 0xff00_0000
                            | u32::from(c[0]) << 16
                            | u32::from(c[1]) << 8
                            | u32::from(c[2]);
                    }
                    h.compose(bmp, Some(&outline), 0);
                    for (dst, &src) in frame_buf.as_chunks_mut::<4>().0.iter_mut().zip(&bmp.pixels)
                    {
                        dst[0] = ((src >> 16) & 0xff) as u8;
                        dst[1] = ((src >> 8) & 0xff) as u8;
                        dst[2] = (src & 0xff) as u8;
                        dst[3] = 0xff;
                    }
                }
                ffmpeg.write_frame(&frame_buf)?;
            }
        }

        let frames = ffmpeg.finish()?;
        println!(
            "TFL video capture: {} frames ({}x{} @ {} fps, ticks {}..={}) in {:.2} s -> {}",
            frames,
            width,
            height,
            spec.fps,
            spec.range.start,
            spec.range.end,
            started.elapsed().as_secs_f64(),
            spec.output.display()
        );
        anyhow::Ok(())
    })
}
