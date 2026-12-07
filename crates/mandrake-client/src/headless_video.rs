use crate::args::{self, Args};
use crate::effects::{
    build_ambient_local_projectiles, load_local_projectiles, load_particle_field,
    update_particle_field,
};
use crate::game_speed::NORMAL_SPEED;
use crate::headless::{HeadlessInterface, UnitTickRecord, record_unit_tick};
use crate::headless_render::{Offscreen, headless_device};
use crate::interface_setup::{load_hud_with_metaserver, load_minimap_with_metaserver, world_frame};
use crate::model_instances::{follow_sim_model_animations, tick_model_animations};
use crate::myth2_rig::{
    Myth2RenderRig, RigBuildMode, RigBuildSpec, RigFrame, RigLandscapeMode, RigTargets,
};
use crate::region_view::{minimap_outline, view_bars};
use crate::render_passes::{BarTargets, PassSkips, encode_bars, scale_bars};
use crate::scenery_billboards::refresh_static_scenery;
use crate::startup::Startup;
use crate::unit_anim::{self, UnitAnimator};
use crate::video_capture::{CaptureSpec, FfmpegPipe};
use crate::world_assembly::LocalOverlays;
use crate::{
    camera_control, console, controls, corpse, film_report, hud, interface_state, map_sound, media,
    minimap, move_marker, object_history, ui_scale,
};
use mandrake_common::LocalRandom;
use mandrake_render::{BillboardRenderer, OverlayRenderer};
use mandrake_view::camera::ObserverController;
use std::time::Instant;
use tracing::info;

pub(crate) fn run_myth2_video_capture(
    args: Args,
    start: Startup,
    spec: CaptureSpec,
) -> anyhow::Result<()> {
    let Startup {
        interface,
        mesh_tag,
        mesh_name,
        mesh_data,
        terrain_texture,
        landscape_detail,
        hd_sprite_packs,
        archive,
        large_archive,
        connectors,
        film_plugin_names,
        film_names,
        initial_camera,
        start_state,
        interface_colors,
        interface_collection,
        scenery_objects,
        engine_idle,
        map_load_seed,
        mut sim,
        ..
    } = start;

    let film_plugins: Vec<&str> = film_plugin_names.iter().map(String::as_str).collect();
    let map_fog = crate::fog::MapFog::at_map_load_headless(&args, &mesh_tag);
    let lighting = crate::lighting::MapLighting::at_map_load_headless(&args, &mesh_tag, &mesh_name);
    let view = crate::app::view_settings::ViewSettings::of(&args);
    let fire_enhanced = view.fire == args::Fire::Enhanced;
    let mut fire_state = crate::fire_fx::FireFxState::default();
    let water_settings = (args.water == Some(args::Water::Enhanced))
        .then(|| crate::water_config::load(args.conf.as_deref(), true, mesh_tag.mesh_id.as_str()));

    if let Some(team) = args.select_team {
        for unit in sim.units.values_mut() {
            unit.selected = unit.team == team;
        }
    }
    if let Some(tag) = &args.select_unit {
        for unit in sim.units.values_mut() {
            unit.selected = unit.archetype.as_str() == tag.as_str();
        }
    }
    if let Some(ids) = &args.select_ids {
        for unit in sim.units.values_mut() {
            unit.selected = ids.contains(&unit.id);
        }
    }

    let ui_mode = args.ui_scale.unwrap_or_default();
    let ui = ui_scale::UiScale::new(ui_mode, args.width, args.height);
    let ui_filter = ui_mode.filter(args.ui_filter);
    let (logical_w, logical_h) = ui.logical;

    let metaserver = args.metaserver_plugin.as_deref();
    let mut headless_minimap = if args.hud {
        load_minimap_with_metaserver(
            &args.archive,
            &film_plugins,
            interface.menu_art.plugin_name(),
            metaserver,
            Some(&mesh_data),
            &mesh_tag,
            &sim,
            (logical_w, logical_h),
        )
    } else {
        None
    };
    if let Some(mm) = headless_minimap.as_mut() {
        mm.update(
            &crate::world_view::myth2::units_view(&sim),
            media::local_time(0),
            world_frame(logical_w, logical_h).0,
        );
    }
    let mut headless_hud = if args.hud {
        load_hud_with_metaserver(
            &args.archive,
            &film_plugins,
            metaserver,
            Some(&mesh_data),
            &mesh_tag,
            &sim,
            map_load_seed,
            ((logical_w, logical_h), interface),
        )
    } else {
        None
    };

    let run_controls = if args.caps_lock || args.hud {
        controls::load(args.conf.as_deref(), true).0
    } else {
        controls::Controls::defaults()
    };
    let headless_interface = HeadlessInterface {
        caps_lock: args
            .caps_lock
            .then(|| interface_state::caps_lock_mode(run_controls.options.caps_lock)),
        hover: match args.hover.as_deref() {
            None => None,
            Some(&[x, y]) => Some((x, y)),
            Some(v) => anyhow::bail!("--hover takes X,Y, got {} values", v.len()),
        },
        command_targets: args.command_targets.clone().unwrap_or_default(),
        tfl_selection_boxes: args.tfl_selection_boxes,
        order_hide: interface_state::OrderFlagHide::default(),
        pick_up_target: mandrake_view::selection::state::TargetHighlight::default(),
    };

    let camera_frame =
        mandrake_view::model_surfaces::WorldFrame::new(mesh_tag.cell_width, mesh_tag.cell_height);
    let mesh_cells = (
        i32::from(mesh_tag.cell_width),
        i32::from(mesh_tag.cell_height),
    );
    let mut headless_observer = ObserverController::from_camera(&initial_camera);
    let mut camera_control = camera_control::CameraControl::new_for_map(
        sim.game_option_flags(),
        camera_control::INTERPOLATION_PREFERENCE,
    );
    if let Some(state) = start_state {
        camera_control.seed(state, &mut headless_observer, camera_frame);
    }
    let mut camera_runs = 0usize;

    let mut particle_field = load_particle_field(
        &archive,
        large_archive.as_ref(),
        &mesh_tag,
        &sim,
        camera_control
            .observer(&headless_observer, camera_frame)
            .location()
            .point,
    );
    let mut local_projectiles =
        load_local_projectiles(&archive, large_archive.as_ref(), &sim, &mesh_tag);
    let local_sprites = move_marker::LocalSprites::new();
    let mut unit_animator = UnitAnimator::with_engine_idle(engine_idle.clone());
    let mut engine_state = engine_idle;
    let start_motions = unit_anim::unit_motions(&sim, engine_state.as_ref());
    unit_animator.seed_motions(start_motions);
    unit_animator.set_glide(spec.fps > crate::video_capture::SIM_TICKS_PER_SECOND);

    let (width, height) = (args.width, args.height);
    let started = Instant::now();

    pollster::block_on(async {
        let (device, queue) = headless_device("Headless Video Device").await?;
        let scene_format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let interface_format = BillboardRenderer::interface_view_format(scene_format);
        let mut rig = Myth2RenderRig::new(
            device,
            queue,
            RigBuildSpec {
                output_size: (width, height),
                scene_format,
                interface_format,
                resolution_scale: view.resolution_scale,
                reflection_soft_edge: view.reflection_soft_edge,
                fire_enhanced,
                water: water_settings.as_ref(),
                terrain_texture: terrain_texture.as_ref(),
                landscape_detail: landscape_detail.as_deref(),
                hd_sprites: view.hd_sprites,
                hd_sprite_packs: &hd_sprite_packs,
                archive: &archive,
                large_archive: large_archive.as_ref(),
                mesh_tag: &mesh_tag,
                connectors: &connectors,
                interface_collection: interface_collection.as_ref(),
                interface_colors,
                scenery_objects,
                sim: &sim,
                camera_eye: initial_camera.eye_position(),
                mode: RigBuildMode::Incremental,
                progress: None,
            },
            None,
        );

        let scene_size = rig.scene_size((width, height));
        let mut landscape_edits: Vec<corpse::LandscapeEdit> = Vec::new();
        let mut lightning_random = LocalRandom::new(0);

        let target = Offscreen::new(
            &rig.device,
            (width, height),
            rig.billboard_renderer.interface_format,
        );
        let staging = target.create_staging_buffer(&rig.device);
        let mut frame_buf: Vec<u8> = Vec::new();

        let mut hud_gpu = if args.hud {
            let overlay =
                OverlayRenderer::new(&rig.device, rig.billboard_renderer.interface_format);
            let scaler = mandrake_render::InterfaceScaler::new(&rig.device, overlay.format);
            Some((
                overlay,
                hud::HudImages::default(),
                minimap::MinimapImages::default(),
                scaler,
            ))
        } else {
            None
        };

        let ambient_camera = |observer: &ObserverController, moved: bool| {
            let mut camera = initial_camera.clone();
            if moved {
                let (half_w, half_d) = (camera_frame.half_width, camera_frame.half_height);
                observer.apply_to(&mut camera, |x, z| {
                    mesh_tag.terrain_height_at(half_w - x, z + half_d)
                });
            }
            camera
        };
        if let Some(local) = local_projectiles.as_mut() {
            build_ambient_local_projectiles(
                local,
                &sim,
                &mesh_tag,
                rig.sprite_mgr.scenery_objects.media.as_deref(),
                &ambient_camera(&headless_observer, camera_runs > 0),
                ((width, height), view_bars(&ui)),
                0,
            );
        }

        let mut unit_scratch: Vec<UnitTickRecord> = Vec::with_capacity(1);

        macro_rules! step_tick {
            ($tick:expr) => {{
                let tick: u32 = $tick;
                if let Some(mm) = headless_minimap.as_mut() {
                    mm.before_tick(
                        sim.current_tick,
                        crate::world_view::myth2::minimap_view(&sim).as_ref(),
                    );
                }
                if let Some(local) = local_projectiles.as_mut() {
                    local.record_history();
                }
                film_report::step(&mut sim);
                let combat_events = sim.drain_combat_events();
                for event in &combat_events {
                    landscape_edits.extend(crate::world_view::myth2::landscape_edit(event, &sim));
                    if let Some(local) = local_projectiles.as_mut() {
                        local.start_for_event(event);
                    }
                }
                if fire_enhanced {
                    fire_state.observe_tick(
                        &sim,
                        &combat_events,
                        (mesh_tag.cell_width, mesh_tag.cell_height),
                    );
                }
                if let Some(local) = local_projectiles.as_mut() {
                    let visible = engine_state.as_ref().map(|e| move |x, y| e.cell_bits(x, y));
                    local.update_from_sim(
                        1,
                        &sim,
                        (
                            i32::from(mesh_tag.cell_width),
                            i32::from(mesh_tag.cell_height),
                        ),
                        visible.as_ref().map(|v| v as &dyn Fn(i32, i32) -> u32),
                    );
                    landscape_edits.extend(
                        local
                            .take_stains()
                            .into_iter()
                            .map(corpse::LandscapeEdit::Stain),
                    );
                }
                let scenery_update = rig
                    .sprite_mgr
                    .scenery_objects
                    .follow(crate::world_view::myth2::scenery_view(&sim.engine));
                if sim.engine_stop.is_some() {
                    tick_model_animations(&mut rig.model_instances);
                } else {
                    follow_sim_model_animations(
                        &mut rig.model_instances,
                        &sim,
                        &mut rig.sprite_mgr.scenery_objects.media,
                    );
                }
                rig.sync_models_and_terrain_after_tick(
                    &mesh_tag,
                    &sim,
                    &archive,
                    large_archive.as_ref(),
                    landscape_detail.as_deref(),
                    scenery_update,
                    false,
                );
                rig.scenery_animator.tick(&rig.sprite_mgr.scenery_visuals);
                if scenery_update {
                    let eye = ambient_camera(&headless_observer, camera_runs > 0).eye_position();
                    refresh_static_scenery(
                        &mut rig,
                        &mesh_tag,
                        &connectors,
                        &sim,
                        media::local_time(sim.current_tick),
                        eye,
                    );
                }

                let runs = camera_control.after_tick(
                    &mut sim,
                    tick as i32 - 1,
                    &mut headless_observer,
                    camera_frame,
                    mesh_cells,
                );
                camera_runs += runs.len();
                if let Some(field) = particle_field.as_mut() {
                    let observer = camera_control
                        .observer(&headless_observer, camera_frame)
                        .location()
                        .point;
                    update_particle_field(field, &sim, &mesh_tag, 1, observer);
                }
                if let Some(local) = local_projectiles.as_mut() {
                    build_ambient_local_projectiles(
                        local,
                        &sim,
                        &mesh_tag,
                        rig.sprite_mgr.scenery_objects.media.as_deref(),
                        &ambient_camera(&headless_observer, camera_runs > 0),
                        ((width, height), view_bars(&ui)),
                        1,
                    );
                }
                let mut plays = console::take_sound_plays(&mut sim);
                map_sound::resolve_nearest_visible(
                    &mut plays,
                    &sim.engine,
                    headless_minimap.as_ref().map(|m| m.vis.visible.as_slice()),
                    None,
                );
                if let Some(hud) = headless_hud.as_mut() {
                    let _ = hud.print_sound_plays(&plays);
                }
                if let Some(mm) = headless_minimap.as_mut() {
                    let local = media::local_time(sim.current_tick);
                    if args.minimap_toggle.contains(&tick) {
                        let shown = !mm.map.drawn() || mm.map.state == minimap::MapState::FadingOut;
                        mm.set_visible(shown, local);
                    }
                    mm.update(
                        &crate::world_view::myth2::units_view(&sim),
                        local,
                        world_frame(logical_w, logical_h).0,
                    );
                }
                unit_scratch.clear();
                record_unit_tick(&sim, &mut engine_state, &mut unit_scratch);
                if let Some(rec) = unit_scratch.pop() {
                    unit_animator.replay_tick(rec.engine, rec.motions);
                    unit_animator.tick(rec.states.iter().copied(), &rig.sprite_mgr.unit_visuals);
                }
            }};
        }

        if spec.range.start > 0 {
            info!(
                "Advancing Myth II simulation to tick {}...",
                spec.range.start
            );
            for tick in 1..=spec.range.start {
                step_tick!(tick);
                if camera_control.user_camera_locked() {
                    let now_ms = (u64::from(tick) * 1000 / 30) as u32;
                    camera_control.interpolate_observer(
                        now_ms,
                        NORMAL_SPEED,
                        &mut headless_observer,
                        camera_frame,
                    );
                }
            }
        }

        let mut ffmpeg = FfmpegPipe::spawn(width, height, spec.fps, &spec.output)?;
        info!(
            "Capturing Myth II ticks {}..={} at {} fps ({} frames, {}x{}) -> {}",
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
                step_tick!(sim_tick);
            }
            rig.update_team_cache(&sim);
            if let Some(hud) = headless_hud.as_mut() {
                hud.update_console(media::local_time(sim.current_tick));
                hud.stop_line = console::stop_text(&sim);
                let keyed = args.scores
                    || (args.caps_lock
                        && run_controls.options.caps_lock == controls::CapsLock::PlayerStats);
                hud.update_scores(&sim, &film_names, keyed);
                hud.set_key_bindings(args.key_bindings.then_some(&run_controls));
                let ids = args.select_ids.clone().unwrap_or_else(|| {
                    let mut ids: Vec<u32> = sim
                        .units
                        .values()
                        .filter(|u| u.selected)
                        .map(|u| u.id)
                        .collect();
                    ids.sort_unstable();
                    ids
                });
                hud.set_selection(&sim.engine, &ids);
            }

            let local_time = media::local_time(sim.current_tick);

            for sub in spec.frames_for_tick(sim_tick) {
                let fraction = object_history::frame_fraction(sub.render_fraction);
                unit_animator.set_fraction(fraction);

                if camera_control.user_camera_locked() {
                    let now_ms = (sub.wall_seconds * 1000.0).round() as u32;
                    camera_control.interpolate_observer(
                        now_ms,
                        NORMAL_SPEED,
                        &mut headless_observer,
                        camera_frame,
                    );
                }

                let mut view_camera = initial_camera.clone();
                if camera_runs > 0 {
                    let (half_w, half_d) = (camera_frame.half_width, camera_frame.half_height);
                    headless_observer.apply_to(&mut view_camera, |x, z| {
                        mesh_tag.terrain_height_at(half_w - x, z + half_d)
                    });
                }
                camera_control::shake_camera(
                    &mut camera_control,
                    &mut view_camera,
                    camera_frame,
                    sim.current_tick as i32,
                );
                let frame_camera = crate::screenshot::frame_camera(&view_camera);

                let mut encoder =
                    rig.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("Headless Video Frame Encoder"),
                        });
                rig.sync_media(&mut encoder, local_time);
                rig.update_water_frame(
                    local_time,
                    scene_size,
                    sub.wall_seconds,
                    sim.engine.wind.as_ref().map(|w| w.velocity),
                    sub.frame_index == 0,
                );

                let scenery = rig.scenery_billboards_for_frame(
                    &mesh_tag,
                    local_time,
                    frame_camera.eye_position(),
                    fraction,
                );

                let iface = headless_interface.view(
                    &sim,
                    &frame_camera,
                    (width, height),
                    &rig.sprite_mgr,
                    &unit_animator,
                );
                let world =
                    crate::world_view::myth2::drawn_world(&sim, &unit_animator, &rig.sprite_mgr);
                rig.step_water_ripples(&mut encoder, &world, sub.dt_seconds);

                let fog_seconds = sub.fog_seconds(args.fog_time, spec.fps);
                let fire_time = sub.wall_seconds as f32;
                let world_output = rig.render_world_frame(
                    &mut encoder,
                    RigFrame {
                        mesh_tag: &mesh_tag,
                        sim: &sim,
                        world: &world,
                        camera: &frame_camera,
                        scene_size,
                        bars: scale_bars(view_bars(&ui), (width, height), scene_size),
                        animator: &unit_animator,
                        interface: &iface,
                        local_time,
                        band: None,
                        gesture: None,
                        markers: &local_sprites,
                        particles: particle_field.as_ref(),
                        local_projectiles: local_projectiles.as_ref(),
                        local_overlays: LocalOverlays::InRegion,
                        sampling: view.sampling,
                        sprite_filter: view.sprite_filter,
                        fog: (&map_fog, fog_seconds),
                        lighting,
                        fire_time,
                        fire_paused: false,
                        fire_state: Some(&mut fire_state),
                        scenery,
                        lightning_random: &mut lightning_random,
                        landscape: RigLandscapeMode::Incremental {
                            edits: &landscape_edits,
                        },
                    },
                    RigTargets {
                        fallback: target.views(),
                        dst_color: &target.color,
                    },
                    Myth2RenderRig::default_world_passes(
                        wgpu::Color {
                            r: 0.1,
                            g: 0.15,
                            b: 0.22,
                            a: 1.0,
                        },
                        PassSkips::default(),
                    ),
                    None,
                    &mut None,
                );
                let (region_view, view_region) = (
                    world_output.region_view.as_ref(),
                    world_output.view_region.as_ref(),
                );

                if let (Some(hud), Some((overlay, images, map_images, scaler))) =
                    (headless_hud.as_ref(), hud_gpu.as_mut())
                {
                    images.update(overlay, &rig.device, &rig.queue, hud);
                    let map_frame = headless_minimap.as_ref().and_then(|mm| {
                        let outline = minimap_outline(
                            &frame_camera,
                            &mesh_tag,
                            rig.sprite_mgr.scenery_objects.media.as_deref(),
                            region_view.zip(view_region),
                        );
                        map_images.update(overlay, &rig.device, &rig.queue, &mm.map);
                        mm.map
                            .draws(&outline, world_frame(ui.logical.0, ui.logical.1).1)
                    });
                    let mut draws = map_frame
                        .as_ref()
                        .map(|f| map_images.draws(f))
                        .unwrap_or_default();
                    draws.extend(images.console_draws());
                    draws.extend(images.score_draws());
                    draws.extend(images.key_binding_draws());
                    draws.extend(images.draws(hud, view.translucent_bars));
                    encode_bars(
                        BarTargets {
                            device: &rig.device,
                            queue: &rig.queue,
                            overlay,
                            scaler,
                            view: &target.interface,
                            window: (width, height),
                        },
                        &mut encoder,
                        (&ui, ui_filter.into()),
                        &draws,
                        &mut None,
                    );
                }

                target.read_into(&rig.device, &rig.queue, encoder, &staging, &mut frame_buf)?;
                ffmpeg.write_frame(&frame_buf)?;
            }
        }

        let frames = ffmpeg.finish()?;
        film_report::finish(&sim);
        println!(
            "Myth II video capture: {} frames ({}x{} @ {} fps, ticks {}..={}) in {:.2} s -> {}",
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
    })
}
