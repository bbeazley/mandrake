use crate::app::render::LandscapeUpload;
use crate::args::{self, Args};
use crate::effects::{
    build_ambient_local_projectiles, load_local_projectiles, load_particle_field,
    update_particle_field,
};
use crate::game_speed::NORMAL_SPEED;
use crate::headless::{HeadlessInterface, UnitTickRecord, record_unit_tick};
use crate::headless_render::{Offscreen, headless_device};
use crate::interface_setup::{load_hud, load_minimap, world_frame};
use crate::landscape_edit::apply_landscape_edit;
use crate::map_load::build_terrain_mesh;
use crate::model_instances::{
    animating_shadow_overlays, attach_model_media, changed_animating_shadow_rects,
    follow_sim_model_animations, load_model_instances, tick_model_animations,
};
use crate::region_view::{minimap_outline, view_bars};
use crate::render_passes::{
    BarTargets, PassRule, PassSkips, WorldPasses, WorldTargets, encode_bars, scale_bars,
};
use crate::scenery_billboards::{
    ObjectShadow, SceneryPart, SceneryView, apply_reflection_ripples,
    generate_connector_billboards, generate_scenery_billboards,
};
use crate::sprite_manager::ClientSpriteManager;
use crate::startup::Startup;
use crate::unit_anim::{self, UnitAnimator};
use crate::video_capture::{CaptureSpec, FfmpegPipe};
use crate::world_assembly::{LocalOverlays, Myth2Gpu, Myth2Lighting, Myth2View, Myth2World};
use crate::{
    camera_control, console, controls, corpse, film_report, hud, interface_state, map_sound, media,
    minimap, move_marker, object_bounds, object_history, scenery, ui_scale,
};
use mandrake_render::{
    BillboardRenderer, ModelRenderer, OverlayRenderer, RenderPipelineConfig, TerrainRenderer,
    TranslucentBatch,
};
use mandrake_tag::sound_manager::LocalRandom;
use mandrake_view::billboard::BillboardInstance;
use mandrake_view::camera::ObserverController;
use mandrake_view::landscape::{LandscapeTexels, PixelRect, ShadeOverlay, changed_overlay_rects};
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

    let mut headless_minimap = if args.hud {
        load_minimap(
            &args.archive,
            &film_plugins,
            interface.menu_art.plugin_name(),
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
        load_hud(
            &args.archive,
            &film_plugins,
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
    let mut engine_state = engine_idle.clone();
    let start_motions = unit_anim::unit_motions(&sim, engine_state.as_ref());
    let mut unit_animator = UnitAnimator::with_engine_idle(engine_idle);
    unit_animator.seed_motions(start_motions);
    unit_animator.set_glide(spec.fps > crate::video_capture::SIM_TICKS_PER_SECOND);

    let (width, height) = (args.width, args.height);
    let started = Instant::now();

    pollster::block_on(async {
        let (device, queue) = headless_device("Headless Video Device").await?;
        let config = RenderPipelineConfig {
            width,
            height,
            target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        };
        let mut terrain_renderer = TerrainRenderer::new(&device, &queue, &config);
        terrain_renderer.set_detail(&device, &queue, landscape_detail.as_deref());
        let cell_size = 1.0f32;

        let model_renderer = ModelRenderer::new(&device, &queue, &config);
        let (mut model_meshes, mut model_instances) = load_model_instances(
            &device,
            &queue,
            &model_renderer,
            &archive,
            large_archive.as_ref(),
            &mesh_tag,
        );
        let mut model_effect_cache = crate::model_effects::EffectMeshCache::default();

        let mut billboard_renderer = BillboardRenderer::new(&device, &queue, &config);
        let mut sprite_mgr = ClientSpriteManager::build_with_hd_sprites(
            &device,
            &queue,
            &billboard_renderer.texture_bind_group_layout,
            &archive,
            large_archive.as_ref(),
            &mesh_tag,
            &connectors,
            interface_collection.as_ref(),
            Some(&corpse::EngineDeathGroups::of(&sim.engine)),
            object_bounds::mons_postprocess_of(&sim),
            &scenery_objects.team_colours,
            view.hd_sprites,
            &hd_sprite_packs,
        );
        sprite_mgr.interface_colors = interface_colors;
        sprite_mgr.scenery_objects = scenery_objects;
        {
            let archives: Vec<&mandrake_tag::TagArchive> = large_archive
                .as_ref()
                .into_iter()
                .chain(std::iter::once(&archive))
                .collect();
            attach_model_media(
                &device,
                &model_renderer,
                &mut model_instances,
                &model_meshes,
                &archives,
                &mut sprite_mgr.scenery_objects.media,
            );
        }

        let mut mesh_ripple = crate::mesh_ripple::MeshRipple::new(
            sprite_mgr
                .scenery_objects
                .media
                .as_deref()
                .and_then(|m| m.lod.as_ref()),
        );
        let mut terrain_mesh = build_terrain_mesh(
            &device,
            mesh_ripple.mesh(&mesh_tag),
            cell_size,
            sprite_mgr.scenery_objects.media.as_deref(),
            landscape_detail.as_deref(),
            mesh_ripple.lod(),
        );
        let mut media_time: Option<i32> = None;

        let mut water = match (
            water_settings.as_ref(),
            sprite_mgr.scenery_objects.media.as_deref(),
        ) {
            (Some(settings), Some(map)) => {
                let mut w = mandrake_render::water::WaterShading::new(
                    &device,
                    &queue,
                    &terrain_renderer,
                    mesh_ripple.mesh(&mesh_tag),
                    cell_size,
                    map.surface,
                    settings,
                    billboard_renderer.interface_format,
                    &billboard_renderer,
                );
                w.update_terrain(&device, &queue, mesh_ripple.mesh(&mesh_tag), &terrain_mesh);
                Some(w)
            }
            _ => None,
        };
        let mut ripple_sources = crate::water_ripples_input::RippleSources::default();

        let mut scenery_animator = scenery::SceneryAnimator::new(
            &mesh_tag,
            &sprite_mgr.scenery_objects,
            &sprite_mgr.scenery_visuals,
        );
        let (mut static_billboards, scenery_ripples, static_shadows) = generate_scenery_billboards(
            &mesh_tag,
            &sprite_mgr,
            media::local_time(0),
            SceneryView::new(
                &mesh_tag,
                initial_camera.eye_position(),
                &scenery_animator,
                0,
            ),
            SceneryPart::Static,
        );
        static_billboards.extend(generate_connector_billboards(
            &mesh_tag,
            &connectors,
            &sprite_mgr,
        ));
        let static_lights =
            crate::lighting::extract_static_torch_lights(&static_shadows, &sim, &mesh_tag);

        let bed = match (
            terrain_texture.as_ref(),
            water.as_ref(),
            water_settings.as_ref(),
            sprite_mgr.scenery_objects.media.as_deref(),
        ) {
            (Some(tex), Some(_), Some(settings), Some(map)) if settings.river_bed => {
                crate::water_bed::repainted_texture(tex, &mesh_tag, &map.coverage)
            }
            _ => None,
        };
        let mut landscape = terrain_texture.as_ref().map(|original| {
            let tex = bed.as_ref().unwrap_or(original);
            let texels = LandscapeTexels::new(tex, &mesh_tag.landscape_shading);
            let overlays: Vec<ShadeOverlay<'_>> = static_shadows
                .iter()
                .map(ObjectShadow::overlay)
                .chain(animating_shadow_overlays(&model_instances))
                .collect();
            let rgba = texels.rgba(&overlays);
            if let Some(water) = water.as_mut() {
                let painted = bed
                    .as_ref()
                    .map(|_| crate::water_bed::painted_rgba(&rgba, &texels, &original.color_index));
                water.set_landscape(
                    &queue,
                    &mesh_tag,
                    &texels,
                    painted.as_deref().unwrap_or(&rgba),
                );
            }
            let texture = terrain_renderer.create_landscape_texture(
                &device,
                &queue,
                texels.width,
                texels.height,
                &rgba,
            );
            (texels, texture)
        });

        let mut landscape_edits: Vec<corpse::LandscapeEdit> = Vec::new();
        let mut landscape_edits_applied = 0usize;
        let mut stain_random = LocalRandom::new(0);
        let mut moving_shadows: Vec<ObjectShadow> = Vec::new();
        let mut scenery_shadow_rects: Vec<PixelRect> = Vec::new();
        let mut lightning_random = LocalRandom::new(0);

        let mut category2_batch = TranslucentBatch::new(&device);
        let mut reflection_batch = mandrake_render::ReflectionBatch::new(&device);
        let mut translucent_batch = TranslucentBatch::new(&device);
        let mut scene_scale = None;
        let scaled = mandrake_render::SceneScaleTarget::ensure(
            &mut scene_scale,
            &device,
            (width, height),
            view.resolution_scale,
            config.target_format,
            billboard_renderer.interface_format,
        );
        let scene_size = scaled.map_or((width, height), mandrake_render::SceneScaleTarget::size);
        let reflection_edge = view.reflection_soft_edge.then(|| {
            mandrake_render::ReflectionEdge::new(
                &device,
                &RenderPipelineConfig {
                    width: scene_size.0,
                    height: scene_size.1,
                    target_format: wgpu::TextureFormat::R8Unorm,
                    depth_format: Some(wgpu::TextureFormat::Depth32Float),
                },
            )
        });

        let target = Offscreen::new(
            &device,
            (width, height),
            billboard_renderer.interface_format,
        );
        let staging = target.create_staging_buffer(&device);
        let mut frame_buf: Vec<u8> = Vec::new();
        let mut billboard_scratch: Vec<BillboardInstance> = Vec::new();

        let mut hud_gpu = if args.hud {
            let overlay = OverlayRenderer::new(&device, billboard_renderer.interface_format);
            let scaler = mandrake_render::InterfaceScaler::new(&device, overlay.format);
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
                sprite_mgr.scenery_objects.media.as_deref(),
                &ambient_camera(&headless_observer, camera_runs > 0),
                ((width, height), view_bars(&ui)),
                0,
            );
        }

        let mut unit_scratch: Vec<UnitTickRecord> = Vec::with_capacity(1);
        let mut team_cache_tick: Option<u32> = None;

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
                for event in sim.drain_combat_events() {
                    landscape_edits.extend(crate::world_view::myth2::landscape_edit(&event, &sim));
                    if let Some(local) = local_projectiles.as_mut() {
                        local.start_for_event(&event);
                    }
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
                let scenery_update = sprite_mgr
                    .scenery_objects
                    .follow(crate::world_view::myth2::scenery_view(&sim.engine));
                let cells_released = crate::model_effects::follow_sim_model_effects(
                    &mut model_instances,
                    &mut model_meshes,
                    &sim,
                    &mut crate::model_effects::EffectMeshes {
                        device: &device,
                        queue: &queue,
                        renderer: &model_renderer,
                        source: crate::model_instances::ModelTagSource {
                            small: &archive,
                            large: large_archive.as_ref(),
                        },
                        cache: &mut model_effect_cache,
                    },
                    &mut sprite_mgr.scenery_objects.media,
                );
                if sim.engine_stop.is_some() {
                    tick_model_animations(&mut model_instances);
                } else {
                    follow_sim_model_animations(
                        &mut model_instances,
                        &sim,
                        &mut sprite_mgr.scenery_objects.media,
                    );
                }
                let ripple = mesh_ripple.follow(&mesh_tag, &sim.engine);
                let sine = &mandrake_math::engine::trig_tables().sine;
                let mut rebuild = scenery_update || cells_released;
                if !rebuild && (ripple.lod_changed || !ripple.cells.is_empty()) {
                    let _ = terrain_mesh.apply_cell_heights(&queue, &ripple.cells, sine);
                    if ripple.lod_changed {
                        let upload =
                            terrain_mesh.apply_lod_words(&device, &queue, mesh_ripple.lod(), sine);
                        rebuild = upload.is_none();
                    }
                    if let Some(water) = water.as_mut() {
                        water.update_terrain(
                            &device,
                            &queue,
                            mesh_ripple.mesh(&mesh_tag),
                            &terrain_mesh,
                        );
                    }
                }
                if rebuild {
                    terrain_mesh = build_terrain_mesh(
                        &device,
                        mesh_ripple.mesh(&mesh_tag),
                        cell_size,
                        sprite_mgr.scenery_objects.media.as_deref(),
                        landscape_detail.as_deref(),
                        mesh_ripple.lod(),
                    );
                    media_time = None;
                    if let Some(water) = water.as_mut() {
                        water.update_terrain(
                            &device,
                            &queue,
                            mesh_ripple.mesh(&mesh_tag),
                            &terrain_mesh,
                        );
                    }
                }
                scenery_animator.tick(&sprite_mgr.scenery_visuals);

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
                        sprite_mgr.scenery_objects.media.as_deref(),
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
                    unit_animator.tick(rec.states.iter().copied(), &sprite_mgr.unit_visuals);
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
            if team_cache_tick != Some(sim.current_tick) {
                team_cache_tick = Some(sim.current_tick);
                sprite_mgr.update_team_cache(
                    &device,
                    &queue,
                    &billboard_renderer.texture_bind_group_layout,
                    &sim,
                );
            }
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

                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Headless Video Frame Encoder"),
                });
                if media_time != Some(local_time) {
                    media_time = Some(local_time);
                    terrain_mesh.update_media(
                        &device,
                        &queue,
                        &mut encoder,
                        local_time,
                        &mandrake_math::engine::trig_tables().sine,
                    );
                }

                if let Some(water) = water.as_mut() {
                    water.update(&queue, local_time);
                    water.ensure_reflection_layer(&device, scene_size);
                    let wind = sim.engine.wind.as_ref().map(|w| w.velocity);
                    water.set_wind(&queue, sub.wall_seconds, wind);
                    if sub.frame_index == 0 {
                        water.flush_waves(&queue);
                        water.set_wind(&queue, sub.wall_seconds, wind);
                    }
                }

                billboard_scratch.clear();
                billboard_scratch.extend_from_slice(&static_billboards);
                if let Some(map_media) = sprite_mgr.scenery_objects.media.as_deref() {
                    apply_reflection_ripples(
                        &mut billboard_scratch,
                        &scenery_ripples,
                        map_media,
                        local_time,
                    );
                }
                let (mut dynamic_scenery, dynamic_ripples, frame_moving_shadows) =
                    generate_scenery_billboards(
                        &mesh_tag,
                        &sprite_mgr,
                        local_time,
                        SceneryView::new(
                            &mesh_tag,
                            frame_camera.eye_position(),
                            &scenery_animator,
                            fraction,
                        ),
                        SceneryPart::Dynamic,
                    );
                if let Some(map_media) = sprite_mgr.scenery_objects.media.as_deref() {
                    apply_reflection_ripples(
                        &mut dynamic_scenery,
                        &dynamic_ripples,
                        map_media,
                        local_time,
                    );
                }
                billboard_scratch.extend(dynamic_scenery);
                let active_billboards = std::mem::take(&mut billboard_scratch);

                let iface = headless_interface.view(
                    &sim,
                    &frame_camera,
                    (width, height),
                    &sprite_mgr,
                    &unit_animator,
                );
                let world =
                    crate::world_view::myth2::drawn_world(&sim, &unit_animator, &sprite_mgr);

                if let Some(water) = water.as_mut().filter(|w| w.has_ripples()) {
                    let effects = sprite_mgr
                        .scenery_objects
                        .media
                        .as_deref()
                        .map_or(&[][..], |m| &m.effect_sprites[..]);
                    let disturbances = ripple_sources.gather(&world, effects);
                    water.step_ripples(&queue, &mut encoder, sub.dt_seconds, &disturbances);
                }

                let mut gpu = Myth2Gpu {
                    device: &device,
                    queue: &queue,
                    terrain_renderer: &terrain_renderer,
                    terrain_mesh: &terrain_mesh,
                    model_renderer: &model_renderer,
                    billboard_renderer: &mut billboard_renderer,
                    sprite_mgr: &sprite_mgr,
                    model_instances: &model_instances,
                    model_meshes: &model_meshes,
                    category2_batch: &mut category2_batch,
                    reflection_batch: &mut reflection_batch,
                    translucent_batch: &mut translucent_batch,
                    reflection_edge: reflection_edge.as_ref(),
                };
                let fog_seconds = sub.fog_seconds(args.fog_time, spec.fps);
                let scene = Myth2World::prepare(
                    &Myth2View {
                        mesh_tag: &mesh_tag,
                        sim: &sim,
                        world: &world,
                        camera: &frame_camera,
                        size: scene_size,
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
                        lighting: Some(Myth2Lighting {
                            ambient_tint: lighting.ambient_tint,
                            enabled: lighting.enabled,
                            intensity: lighting.light_intensity,
                            static_lights: &static_lights,
                        }),
                    },
                    &mut gpu,
                    (active_billboards, frame_moving_shadows),
                    &mut lightning_random,
                    &mut None,
                    |new_moving_shadows| {
                        let shadows_changed = moving_shadows != new_moving_shadows;
                        if let Some((texels, texture)) = landscape.as_mut() {
                            let mut dirty = std::mem::take(&mut scenery_shadow_rects);
                            for edit in &landscape_edits[landscape_edits_applied..] {
                                dirty.extend(apply_landscape_edit(
                                    &sprite_mgr,
                                    texels,
                                    edit,
                                    &mut stain_random,
                                ));
                            }
                            landscape_edits_applied = landscape_edits.len();
                            let moving = if shadows_changed {
                                let shown: Vec<ShadeOverlay<'_>> =
                                    moving_shadows.iter().map(ObjectShadow::overlay).collect();
                                let moving: Vec<ShadeOverlay<'_>> = new_moving_shadows
                                    .iter()
                                    .map(ObjectShadow::overlay)
                                    .collect();
                                dirty.extend(changed_overlay_rects(
                                    &shown,
                                    &moving,
                                    texels.width,
                                    texels.height,
                                ));
                                Some(moving)
                            } else {
                                None
                            };
                            dirty.extend(changed_animating_shadow_rects(
                                &model_instances,
                                texels.width,
                                texels.height,
                            ));
                            if !dirty.is_empty() {
                                let moving = moving.unwrap_or_else(|| {
                                    new_moving_shadows
                                        .iter()
                                        .map(ObjectShadow::overlay)
                                        .collect()
                                });
                                let overlays: Vec<ShadeOverlay<'_>> = static_shadows
                                    .iter()
                                    .map(ObjectShadow::overlay)
                                    .chain(moving.iter().copied())
                                    .chain(animating_shadow_overlays(&model_instances))
                                    .collect();
                                let mut upload = LandscapeUpload::default();
                                texels.rebuild_regions(&mut dirty, &overlays, |rect, rgba| {
                                    upload.add(rect, rgba)
                                });
                                upload.encode(&device, &queue, &mut encoder, &texture.texture);
                            }
                            dirty.clear();
                            scenery_shadow_rects = dirty;
                        }
                        if shadows_changed {
                            moving_shadows = new_moving_shadows;
                        }
                    },
                );
                let (region_view, view_region) =
                    (scene.region_view.as_ref(), scene.view_region.as_ref());
                let world_targets = match scaled {
                    Some(s) => WorldTargets {
                        color: s.color_view(),
                        interface: s.interface_view(),
                        depth: s.depth_view(),
                    },
                    None => target.views(),
                };
                scene.encode(
                    &gpu,
                    &mut encoder,
                    &world_targets,
                    landscape.as_ref().map(|(_, t)| &t.bind_group),
                    water.as_ref(),
                    WorldPasses {
                        rule: PassRule::Myth2,
                        clear: wgpu::Color {
                            r: 0.1,
                            g: 0.15,
                            b: 0.22,
                            a: 1.0,
                        },
                        skip: PassSkips::default(),
                    },
                    None,
                );
                if let Some(s) = scaled {
                    s.blit(&mut encoder, &target.color);
                }

                if let (Some(hud), Some((overlay, images, map_images, scaler))) =
                    (headless_hud.as_ref(), hud_gpu.as_mut())
                {
                    images.update(overlay, &device, &queue, hud);
                    let map_frame = headless_minimap.as_ref().and_then(|mm| {
                        let outline = minimap_outline(
                            &frame_camera,
                            &mesh_tag,
                            sprite_mgr.scenery_objects.media.as_deref(),
                            region_view.zip(view_region),
                        );
                        map_images.update(overlay, &device, &queue, &mm.map);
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
                            device: &device,
                            queue: &queue,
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

                target.read_into(&device, &queue, encoder, &staging, &mut frame_buf)?;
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
