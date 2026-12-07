use std::path::PathBuf;

use mandrake_m3_sim::{M3GameOutcomeKind, M3Sim};
use tracing::warn;

use crate::args::Args;
use crate::clock::Instant;
use crate::headless_render::{Offscreen, headless_device};
use crate::m3_hud::M3ScreenFade;
use crate::ui_scale::UiScale;

use super::hud_sync::{M3CasualtyTracker, compute_script_fade, initial_m3_hud_state_for_team};
use super::map::{M3Map, init_m3_sim, start_camera};
use super::ragdoll::M3RagdollManager;
use super::scene::M3GpuScene;

pub(super) fn run_m3_headless(args: &Args, map: &M3Map) -> anyhow::Result<()> {
    if let Some(spec) = args.capture_spec() {
        return run_m3_video_capture(args, map, &spec);
    }
    let (mut sim_opt, is_replay) = init_m3_sim(map, args, true);
    let mut ragdolls = args.m3_ragdolls_enabled().then(M3RagdollManager::new);
    let mut casualty_tracker = M3CasualtyTracker::default();
    if let Some(sim) = sim_opt.as_mut() {
        let local_team = sim.local_player_team();
        casualty_tracker.observe_team_units(
            sim.tick,
            sim.monsters
                .iter()
                .filter(|m| {
                    local_team >= 0
                        && m.team == local_team
                        && !sim
                            .data
                            .monster_defs
                            .get(&m.monster_tag)
                            .is_some_and(|d| d.is_ambient() || d.monster_class() == 6)
                })
                .map(|m| (m.identifier, m.alive)),
        );
        let target_ticks = if args.ticks > 0 {
            args.ticks
        } else if is_replay && args.screenshot.is_none() {
            sim.data.film.header.end_tick
        } else {
            0
        };
        while sim.tick < target_ticks {
            if let Err(stop) = sim.step() {
                warn!(
                    "Myth III headless sim stopped at tick {}: {}",
                    sim.tick, stop.reason
                );
                break;
            }
            if let Some(rm) = ragdolls.as_mut() {
                let deaths = sim.drain_death_events();
                if !deaths.is_empty() {
                    rm.push_death_events(&deaths);
                }
                let explosions = sim.drain_explosion_events();
                if !explosions.is_empty() {
                    rm.push_explosion_events(&explosions);
                }
                if rm.has_pending_or_active() {
                    let snap = sim.snapshot();
                    rm.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 30.0);
                }
            } else {
                let _ = sim.drain_death_events();
                let _ = sim.drain_explosion_events();
            }
            casualty_tracker.observe_team_units(
                sim.tick,
                sim.monsters
                    .iter()
                    .filter(|m| {
                        local_team >= 0
                            && m.team == local_team
                            && !sim
                                .data
                                .monster_defs
                                .get(&m.monster_tag)
                                .is_some_and(|d| d.is_ambient() || d.monster_class() == 6)
                    })
                    .map(|m| (m.identifier, m.alive)),
            );
            if sim.map_actions.game_outcome.is_some() && args.ticks == 0 {
                break;
            }
        }
        if sim.map_actions.game_outcome.is_some() || (is_replay && args.screenshot.is_none()) {
            println!("{}", sim.carnage_report());
        }
        if args.headless && args.screenshot.is_none() {
            return Ok(());
        }
    }

    let snapshot = sim_opt.as_ref().map(M3Sim::snapshot);
    if let (Some(rm), Some(snap)) = (ragdolls.as_mut(), snapshot.as_ref()) {
        rm.sync_and_step(&map.archive, &map.mesh, snap, None, 1.0, 0.0);
    }
    let sim_tick = snapshot.as_ref().map_or(args.ticks, |s| s.tick);

    let mut camera = crate::screenshot::frame_camera(&start_camera(map, args));
    if let Some(vc) = args.view_camera.as_deref()
        && vc.len() == 6
    {
        camera.target = [vc[0], vc[1], vc[2]];
        camera.distance = vc[3];
        camera.yaw = vc[4];
        camera.pitch = vc[5];
    }
    let out = args
        .screenshot
        .clone()
        .unwrap_or_else(|| PathBuf::from("m3_frame.png"));

    let (device, queue) = pollster::block_on(headless_device("Myth III First Look"))?;
    let width = args.width;
    let height = args.height;

    let mut scene = M3GpuScene::new(
        &device,
        &queue,
        map,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Rgba8Unorm,
        (width, height),
        snapshot.is_some(),
    );
    scene.set_enhanced_fire(&device, &queue, &map.archive, args.fire_enhanced_enabled());
    scene.set_point_light_shadows_enabled(args.lighting == Some(crate::args::Lighting::On));
    let local_team = sim_opt.as_ref().map_or(0, M3Sim::local_player_team);
    let is_mp = sim_opt.as_ref().is_some_and(M3Sim::is_network_game);
    let alliances = sim_opt.as_ref().map_or([0; 16], |s| s.data.alliances);
    let mut hud_state =
        initial_m3_hud_state_for_team(map, snapshot.as_ref(), local_team, is_mp, alliances);
    hud_state.event_banner = casualty_tracker.current(sim_tick);
    if let Some(snap) = snapshot.as_ref() {
        if let Some(outcome) = snap.game_over {
            hud_state.fade = Some(match outcome.kind {
                M3GameOutcomeKind::Victory => M3ScreenFade::to_white(0.5),
                M3GameOutcomeKind::Defeat => M3ScreenFade::to_black(0.5),
            });
        } else if let Some(fade) = snap.fade {
            hud_state.fade = compute_script_fade(fade, snap.tick);
        }
    }
    let offscreen = Offscreen::new(&device, (width, height), wgpu::TextureFormat::Rgba8Unorm);
    let mut scene_scale = None;
    let scaled = mandrake_render::SceneScaleTarget::ensure(
        &mut scene_scale,
        &device,
        (width, height),
        args.resolution_scale,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Rgba8Unorm,
    );

    let render_start = Instant::now();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Myth III First Look Encoder"),
    });
    let ui = UiScale::new(args.ui_scale.unwrap_or_default(), width, height);
    let draw_count = scene.render_scaled(
        &device,
        &queue,
        &mut encoder,
        &offscreen.color,
        &offscreen.interface,
        &offscreen.depth,
        scaled,
        ui,
        args.ui_filter,
        &camera,
        map,
        snapshot.as_ref(),
        None,
        1.0,
        &hud_state,
        &[],
        sim_tick,
        ragdolls.as_mut(),
    );
    let pixels = offscreen.read(&device, &queue, encoder)?;
    let elapsed_ms = render_start.elapsed().as_secs_f64() * 1000.0;

    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let img = image::RgbaImage::from_raw(width, height, pixels)
        .ok_or_else(|| anyhow::anyhow!("Myth III: failed to construct RGBA image"))?;
    img.save(&out)?;

    let active_units = snapshot.as_ref().map_or(scene.unit_count, |s| {
        s.monsters.iter().filter(|m| m.active).count()
    });
    println!(
        "Myth III frame of {} ('{}', tick {}): {} scenery, {} active units ({} model draws), {} grsp, {} local lights in {:.2} ms -> {}",
        map.mesh.mesh.mesh_id,
        map.mesh_name,
        sim_tick,
        scene.scen_count,
        active_units,
        draw_count,
        scene.grsp_count(),
        scene.local_lights.len(),
        elapsed_ms,
        out.display()
    );
    Ok(())
}

fn run_m3_video_capture(
    args: &Args,
    map: &M3Map,
    spec: &crate::video_capture::CaptureSpec,
) -> anyhow::Result<()> {
    let (mut sim_opt, _is_replay) = init_m3_sim(map, args, true);
    let mut ragdolls = args.m3_ragdolls_enabled().then(M3RagdollManager::new);
    let mut casualty_tracker = M3CasualtyTracker::default();
    let observe_units = |sim: &M3Sim, tracker: &mut M3CasualtyTracker| {
        let local_team = sim.local_player_team();
        tracker.observe_team_units(
            sim.tick,
            sim.monsters
                .iter()
                .filter(|m| {
                    local_team >= 0
                        && m.team == local_team
                        && !sim
                            .data
                            .monster_defs
                            .get(&m.monster_tag)
                            .is_some_and(|d| d.is_ambient() || d.monster_class() == 6)
                })
                .map(|m| (m.identifier, m.alive)),
        );
    };

    let mut prev_snapshot = None;
    if let Some(sim) = sim_opt.as_mut() {
        observe_units(sim, &mut casualty_tracker);
        while sim.tick < spec.range.start {
            if sim.tick + 1 == spec.range.start {
                prev_snapshot = Some(sim.snapshot());
            }
            if let Err(stop) = sim.step() {
                warn!(
                    "Myth III headless sim stopped at tick {}: {}",
                    sim.tick, stop.reason
                );
                break;
            }
            if let Some(rm) = ragdolls.as_mut() {
                let deaths = sim.drain_death_events();
                if !deaths.is_empty() {
                    rm.push_death_events(&deaths);
                }
                let explosions = sim.drain_explosion_events();
                if !explosions.is_empty() {
                    rm.push_explosion_events(&explosions);
                }
                if rm.has_pending_or_active() {
                    let snap = sim.snapshot();
                    rm.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 30.0);
                }
            } else {
                let _ = sim.drain_death_events();
                let _ = sim.drain_explosion_events();
            }
            observe_units(sim, &mut casualty_tracker);
        }
    }
    let mut latest_snapshot = sim_opt.as_ref().map(M3Sim::snapshot);
    if let (Some(rm), Some(snap)) = (ragdolls.as_mut(), latest_snapshot.as_ref()) {
        rm.sync_and_step(&map.archive, &map.mesh, snap, None, 1.0, 0.0);
    }

    let mut camera = crate::screenshot::frame_camera(&start_camera(map, args));
    if let Some(vc) = args.view_camera.as_deref()
        && vc.len() == 6
    {
        camera.target = [vc[0], vc[1], vc[2]];
        camera.distance = vc[3];
        camera.yaw = vc[4];
        camera.pitch = vc[5];
    }

    let (device, queue) = pollster::block_on(headless_device("Myth III Headless Video"))?;
    let (width, height) = (args.width, args.height);
    let mut scene = M3GpuScene::new(
        &device,
        &queue,
        map,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Rgba8Unorm,
        (width, height),
        latest_snapshot.is_some(),
    );
    scene.set_enhanced_fire(&device, &queue, &map.archive, args.fire_enhanced_enabled());
    scene.set_point_light_shadows_enabled(args.lighting == Some(crate::args::Lighting::On));
    let offscreen = Offscreen::new(&device, (width, height), wgpu::TextureFormat::Rgba8Unorm);
    let mut scene_scale = None;
    let scaled = mandrake_render::SceneScaleTarget::ensure(
        &mut scene_scale,
        &device,
        (width, height),
        args.resolution_scale,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let staging = offscreen.create_staging_buffer(&device);
    let mut frame_buf: Vec<u8> = Vec::new();
    let ui = UiScale::new(args.ui_scale.unwrap_or_default(), width, height);

    let started = Instant::now();
    let mut ffmpeg =
        crate::video_capture::FfmpegPipe::spawn(width, height, spec.fps, &spec.output)?;

    for sim_tick in spec.range.start..=spec.range.end {
        if sim_tick > spec.range.start
            && let Some(sim) = sim_opt.as_mut()
        {
            prev_snapshot = latest_snapshot.take();
            if let Err(stop) = sim.step() {
                warn!(
                    "Myth III headless sim stopped at tick {}: {}",
                    sim.tick, stop.reason
                );
            } else {
                if let Some(rm) = ragdolls.as_mut() {
                    let deaths = sim.drain_death_events();
                    if !deaths.is_empty() {
                        rm.push_death_events(&deaths);
                    }
                    let explosions = sim.drain_explosion_events();
                    if !explosions.is_empty() {
                        rm.push_explosion_events(&explosions);
                    }
                } else {
                    let _ = sim.drain_death_events();
                    let _ = sim.drain_explosion_events();
                }
                observe_units(sim, &mut casualty_tracker);
            }
            latest_snapshot = Some(sim.snapshot());
        }

        let current_tick = latest_snapshot.as_ref().map_or(sim_tick, |s| s.tick);
        let local_team = sim_opt.as_ref().map_or(0, M3Sim::local_player_team);
        let is_mp = sim_opt.as_ref().is_some_and(M3Sim::is_network_game);
        let alliances = sim_opt.as_ref().map_or([0; 16], |s| s.data.alliances);
        let mut hud_state = initial_m3_hud_state_for_team(
            map,
            latest_snapshot.as_ref(),
            local_team,
            is_mp,
            alliances,
        );
        hud_state.event_banner = casualty_tracker.current(current_tick);
        if let Some(snap) = latest_snapshot.as_ref() {
            if let Some(outcome) = snap.game_over {
                hud_state.fade = Some(match outcome.kind {
                    M3GameOutcomeKind::Victory => M3ScreenFade::to_white(0.5),
                    M3GameOutcomeKind::Defeat => M3ScreenFade::to_black(0.5),
                });
            } else if let Some(fade) = snap.fade {
                hud_state.fade = compute_script_fade(fade, snap.tick);
            }
        }

        let frame_dt = 1.0 / (spec.fps.max(1) as f32);
        for sub in spec.frames_for_tick(sim_tick) {
            let alpha = if spec.fps == crate::video_capture::SIM_TICKS_PER_SECOND
                || prev_snapshot.is_none()
            {
                1.0
            } else {
                sub.render_fraction
            };
            if let (Some(rm), Some(snap)) = (ragdolls.as_mut(), latest_snapshot.as_ref()) {
                rm.sync_and_step(
                    &map.archive,
                    &map.mesh,
                    snap,
                    prev_snapshot.as_ref(),
                    alpha,
                    frame_dt,
                );
            }
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Myth III Video Frame Encoder"),
            });
            scene.render_scaled(
                &device,
                &queue,
                &mut encoder,
                &offscreen.color,
                &offscreen.interface,
                &offscreen.depth,
                scaled,
                ui,
                args.ui_filter,
                &camera,
                map,
                latest_snapshot.as_ref(),
                prev_snapshot.as_ref(),
                alpha,
                &hud_state,
                &[],
                current_tick,
                ragdolls.as_mut(),
            );
            offscreen.read_into(&device, &queue, encoder, &staging, &mut frame_buf)?;
            ffmpeg.write_frame(&frame_buf)?;
        }
    }

    let frames = ffmpeg.finish()?;
    println!(
        "Myth III video capture: {} frames ({}x{} @ {} fps, ticks {}..={}) in {:.2} s -> {}",
        frames,
        width,
        height,
        spec.fps,
        spec.range.start,
        spec.range.end,
        started.elapsed().as_secs_f64(),
        spec.output.display()
    );
    Ok(())
}
