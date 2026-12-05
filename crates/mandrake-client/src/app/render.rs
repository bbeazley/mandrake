use crate::app::frame_budget::{FrameScene, Lap, Mark, lap};
use crate::app::shell::{acquire_surface, clear_target};
use crate::app::{ClientApp, detach};
use crate::game_speed::{self, GameMode, GameSpeed};
use crate::interface_setup::world_frame;
use crate::myth2_rig::{Myth2RenderRig, RigFrame, RigLandscapeMode, RigTargets};
use crate::region_view::{minimap_outline, view_bars};
use crate::render_passes::{BarTargets, WorldTargets, encode_bars, scale_bars, scale_pixel_rect};
use crate::screenshot::{self, Readback};
use crate::ui_scale;
use crate::world_assembly::LocalOverlays;
use crate::{interface_state, media, minimap, window_surface};
use clap::ValueEnum;
use mandrake_render::{DrawInterface, InterfaceFrame};
use tracing::{info, warn};

const HOLD_FRAMES: u32 = 60;

fn budget_scene(sim: &mandrake_sim::Simulation, billboards: usize, models: usize) -> FrameScene {
    let (mut xs, mut ys): (Vec<i32>, Vec<i32>) = sim
        .units
        .values()
        .filter(|u| u.is_alive())
        .map(|u| sim.world_to_command_point(u.position))
        .unzip();
    xs.sort_unstable();
    ys.sort_unstable();
    let middle = |v: &[i32]| v.get(v.len() / 2).map_or(0.0, |&p| p as f32 / 512.0);
    FrameScene {
        tick: sim.current_tick,
        billboards,
        models,
        living: xs.len(),
        living_middle: [middle(&xs), middle(&ys)],
    }
}

impl ClientApp {
    pub(crate) fn render_frame(
        &mut self,
        surface: Option<window_surface::FrameSurface<'_>>,
        front_end: Option<&mut dyn DrawInterface>,
    ) {
        if let Some(budget) = &mut self.frame_budget
            && budget.reached_seek_tick(self.sim.current_tick)
        {
            self.game_speed = GameSpeed::new(
                GameMode::Film,
                false,
                game_speed::parse_speed("1").unwrap_or_default(),
            );
        }
        let mut clock = self
            .frame_budget
            .as_mut()
            .map(|budget| budget.start_frame(self.sim.current_tick));
        self.update_physics_and_simulation();
        lap(&mut clock, Lap::Sim);

        let (
            Some(gpu),
            Some(window_surface::FrameSurface {
                surface,
                canvas,
                config,
            }),
        ) = (&mut self.gpu_state, surface)
        else {
            return;
        };

        let Some(frame) =
            acquire_surface(surface, &gpu.rig.device, config, &mut gpu.surface_timeouts)
        else {
            return;
        };

        lap(&mut clock, Lap::Acquire);

        let target = window_surface::frame_texture(canvas, &frame);
        let formats = window_surface::SurfaceFormats::of(&gpu.surface_config);
        let view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(formats.scene),
            ..Default::default()
        });

        if let Some(reload) = self.fog_reload.as_mut() {
            reload.poll(&mut self.fog);
        }
        if let Some(reload) = self.lighting_reload.as_mut() {
            reload.poll(&mut self.lighting);
        }
        self.fog_seconds = self.fog.seconds_now();
        let local_time = media::local_time(self.sim.current_tick);
        let window = (gpu.surface_config.width, gpu.surface_config.height);
        let scene_size = gpu.rig.ensure_scene_scale(
            window,
            self.resolution_scale,
            formats.scene,
            formats.interface,
        );
        let mut encoder = gpu
            .rig
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Frame Encoder"),
            });
        gpu.rig.sync_media(&mut encoder, local_time);

        gpu.rig.update_water_frame(
            local_time,
            scene_size,
            self.machine_clock.elapsed().as_secs_f64(),
            self.sim.engine.wind.as_ref().map(|w| w.velocity),
            false,
        );
        gpu.rig.update_team_cache(&self.sim);
        let scenery = gpu.rig.scenery_billboards_for_frame(
            &self.mesh_tag,
            local_time,
            self.render_camera.eye_position(),
            self.unit_animator.fraction(),
        );
        self.interface.hovered = self
            .hover
            .hovered()
            .filter(|id| self.sim.units.get(id).is_some_and(|u| u.is_alive()));
        self.interface.caps_lock = self
            .caps_lock_key
            .is_down()
            .then(|| interface_state::caps_lock_mode(self.controls.options.caps_lock));
        let world = crate::world_view::myth2::drawn_world(
            &self.sim,
            &self.unit_animator,
            &gpu.rig.sprite_mgr,
        );
        if gpu.rig.water.as_ref().is_some_and(|w| w.has_ripples()) {
            let now = self.machine_clock.elapsed().as_millis();
            let dt = gpu
                .rig
                .ripple_clock
                .map_or(0.0, |last| now.saturating_sub(last) as f32 / 1000.0);
            gpu.rig.ripple_clock = Some(now);
            gpu.rig.step_water_ripples(&mut encoder, &world, dt);
        }

        let fire_time = self.machine_clock.elapsed().as_secs_f32();
        let skips = self.skip_passes;
        let interface_view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(gpu.rig.billboard_renderer.interface_format),
            ..Default::default()
        });
        let world_output = gpu.rig.render_world_frame(
            &mut encoder,
            RigFrame {
                mesh_tag: &self.mesh_tag,
                sim: &self.sim,
                world: &world,
                camera: &self.render_camera,
                scene_size,
                bars: scale_bars(view_bars(&self.ui), window, scene_size),
                animator: &self.unit_animator,
                interface: &self.interface,
                local_time,
                band: self
                    .selection_machine
                    .band_bounds()
                    .map(|b| scale_pixel_rect(b, window, scene_size)),
                gesture: self.move_gesture.as_ref(),
                markers: &self.local_sprites,
                particles: self.particle_field.as_ref(),
                local_projectiles: self.local_projectiles.as_ref(),
                local_overlays: LocalOverlays::InRegion,
                sampling: self.sampling,
                sprite_filter: self.sprite_filter,
                fog: (&self.fog, self.fog_seconds),
                lighting: self.lighting,
                fire_time,
                fire_paused: self.sim_paused,
                fire_state: Some(&mut self.fire_state),
                scenery,
                lightning_random: &mut self.lightning_random,
                landscape: RigLandscapeMode::Incremental {
                    edits: &self.landscape_edits,
                },
            },
            RigTargets {
                fallback: WorldTargets {
                    color: &view,
                    interface: &interface_view,
                    depth: &gpu.depth_texture_view,
                    color_texture: Some(target),
                },
                dst_color: &view,
            },
            Myth2RenderRig::default_world_passes(
                wgpu::Color {
                    r: 0.12,
                    g: 0.16,
                    b: 0.24,
                    a: 1.0,
                },
                skips.world,
            ),
            gpu.gpu_timer.as_ref(),
            &mut clock,
        );
        let (region_view, view_region) = (
            world_output.region_view.as_ref(),
            world_output.view_region.as_ref(),
        );
        let world_readback = self
            .snapshot_wanted
            .is_some()
            .then(|| Readback::encode(&gpu.rig.device, &mut encoder, target));

        if let (Some(hud), world) = (self.hud.as_mut(), &self.sim.engine) {
            let ids = &self.selected_unit_ids;
            if self.hud_selection.as_ref() != Some(ids) {
                hud.set_selection(world, ids);
                self.hud_selection = Some(ids.clone());
            }
        }
        if let Some(hud) = self.hud.as_mut() {
            if !self.controls.options.use_control_bar_inventory {
                if let Some(shown) = hud.exit_control_bar_inventory() {
                    crate::region_view::VIEW_BARS.set_control_bar(shown);
                }
            } else if hud.control_bar_inventory_open() {
                let monsters =
                    crate::unit_info::selected_monsters(&self.sim.engine, &self.selected_unit_ids);
                let inv = crate::command_bar::SelectionInventory::from_selection(
                    &self.sim.engine,
                    &monsters,
                    hud.tags_lookup(),
                    false,
                    &self.inventory_slot_overrides,
                );
                hud.set_control_bar_inventory_items(inv);
            }
        }
        if let Some(hud) = self.hud.as_mut().filter(|_| !skips.interface) {
            hud.set_paused(self.sim_paused && self.hints_open != Some(true));
            hud.update_console(media::local_time(self.sim.current_tick));
            let keyed = self.scores.toggled
                || self
                    .controls
                    .is_held(crate::controls::ControlAction::ShowScores, &self.held_keys)
                || (self.caps_lock_key.is_down()
                    && self.controls.options.caps_lock == crate::controls::CapsLock::PlayerStats);
            hud.update_scores(&self.sim, &self.film_names, keyed);
            let keys = self.controls.is_held(
                crate::controls::ControlAction::ShowKeyBindings,
                &self.held_keys,
            );
            hud.set_key_bindings(keys.then_some(&self.controls));
            gpu.hud_images
                .update(&gpu.overlay, &gpu.rig.device, &gpu.rig.queue, hud);
            let now_ms = self.machine_clock.elapsed().as_millis() as i32;
            self.detach_menu
                .follow_mode(hud.console.selection_mode, now_ms);
            let menu = self.detach_menu.shown(now_ms).filter(|m| {
                matches!(
                    m.0,
                    detach::MENU_TEAMMATES
                        | detach::MENU_ALLIANCES
                        | detach::MENU_INVENTORY
                        | detach::MENU_INVENTORY_EAGER_FADE
                )
            });
            let w = &self.sim.engine;
            if let (Some((mode, _, _)), Some(tags)) = (menu, hud.prompt_tags()) {
                let rows = match mode {
                    detach::MENU_TEAMMATES => self
                        .sim
                        .statistics()
                        .map(|stats| detach::menu_rows(w, stats.statistics)),
                    detach::MENU_ALLIANCES => Some(detach::alliance_menu_rows(w, &self.film_names)),
                    detach::MENU_INVENTORY | detach::MENU_INVENTORY_EAGER_FADE => {
                        let monsters =
                            crate::unit_info::selected_monsters(w, &self.selected_unit_ids);
                        crate::command_bar::SelectionInventory::from_selection(
                            w,
                            &monsters,
                            hud.tags_lookup(),
                            false,
                            &self.inventory_slot_overrides,
                        )
                        .map(|inv| {
                            let active = (mode == detach::MENU_INVENTORY_EAGER_FADE)
                                .then(|| self.detach_menu.eager_slot());
                            detach::inventory_menu_rows(&inv, active)
                        })
                    }
                    _ => None,
                };
                if let Some(rows) = rows {
                    gpu.detach_menu_images.update(
                        &gpu.overlay,
                        &gpu.rig.device,
                        &gpu.rig.queue,
                        tags,
                        rows,
                        hud.view_frame(),
                    );
                }
            }
            let ui = self.ui;
            let (size, origin) = world_frame(ui.logical.0, ui.logical.1);
            let map_frame = self.minimap.as_mut().and_then(|mm| {
                mm.update(&world, media::local_time(self.sim.current_tick), size);
                let outline = minimap_outline(
                    &self.render_camera,
                    &self.mesh_tag,
                    gpu.rig.sprite_mgr.scenery_objects.media.as_deref(),
                    region_view.zip(view_region),
                );
                gpu.minimap_images
                    .update(&gpu.overlay, &gpu.rig.device, &gpu.rig.queue, &mm.map);
                mm.map.draws(&outline, origin)
            });
            let mut draws = Vec::with_capacity(64);
            if let Some(frame) = map_frame.as_ref() {
                draws.extend(gpu.minimap_images.draws(frame));
            }
            draws.extend(gpu.hud_images.console_draws());
            if let Some((_, band, text)) = menu {
                draws.extend(gpu.detach_menu_images.draws(band, text));
            }
            draws.extend(gpu.hud_images.score_draws());
            draws.extend(gpu.hud_images.fps_draws());
            draws.extend(gpu.hud_images.key_binding_draws());
            draws.extend(gpu.hud_images.draws(hud, self.translucent_bars));
            encode_bars(
                BarTargets {
                    device: &gpu.rig.device,
                    queue: &gpu.rig.queue,
                    overlay: &mut gpu.overlay,
                    scaler: &mut gpu.interface_scaler,
                    view: &interface_view,
                    window,
                },
                &mut encoder,
                (&ui, self.ui_mode.filter(self.ui_filter).into()),
                &draws,
                &mut None,
            );
        }

        if let Some(front_end) = front_end {
            draw_dialogs(
                DialogTargets {
                    device: &gpu.rig.device,
                    queue: &gpu.rig.queue,
                    scaler: &mut gpu.dialog_scaler,
                    view: &interface_view,
                    window,
                    format: gpu.rig.billboard_renderer.interface_format,
                },
                &mut encoder,
                (self.ui, self.ui_mode.filter(self.ui_filter).into()),
                front_end,
            );
        }

        let end_fade = self.map_end.as_ref().map_or(0.0, |end| end.alpha());
        let fade = end_fade.max(self.shell_fade);
        if fade > 0.0 && !skips.fade {
            gpu.screen_fade.encode(&mut encoder, &interface_view, fade);
        }

        window_surface::present_canvas(canvas, &mut encoder, &frame);
        if let Some(timer) = gpu.gpu_timer.as_mut() {
            timer.mark(&mut encoder, Mark::Interface);
            timer.encode_resolve(&gpu.rig.device, &mut encoder);
        }

        if let Some((tick, frames)) = &mut self.hold_at_tick
            && self.sim.current_tick >= *tick
            && *frames <= HOLD_FRAMES
        {
            *frames += 1;
            if *frames == HOLD_FRAMES {
                info!("held at tick {}", self.sim.current_tick);
                self.screenshot_requested = cfg!(not(target_arch = "wasm32"));
            }
        }
        let shot_source = window_surface::screenshot_texture(canvas, &frame, config.color_space);
        let readback = std::mem::take(&mut self.screenshot_requested)
            .then(|| Readback::encode(&gpu.rig.device, &mut encoder, shot_source));
        let command_buffer = encoder.finish();
        lap(&mut clock, Lap::Encode);
        let submission = gpu.rig.queue.submit(std::iter::once(command_buffer));
        lap(&mut clock, Lap::Submit);
        if self.frame_budget.as_ref().is_some_and(|b| b.wait_for_gpu()) {
            let _ = gpu.rig.device.poll(wgpu::PollType::Wait {
                submission_index: Some(submission.clone()),
                timeout: None,
            });
            lap(&mut clock, Lap::GpuWait);
        }
        gpu.rig.queue.present(frame);
        lap(&mut clock, Lap::Present);
        if let Some(end) = self.map_end.as_mut() {
            end.frame_presented(end_fade);
        }
        let billboard_count = world_output.billboard_count;
        if let (Some(budget), Some(clock)) = (self.frame_budget.as_mut(), clock.take()) {
            let scene = budget_scene(
                &self.sim,
                billboard_count,
                gpu.rig
                    .model_instances
                    .iter()
                    .filter(|i| i.in_region.get())
                    .count(),
            );
            budget.end_frame(clock, scene, gpu.gpu_timer.as_mut(), &gpu.rig.device);
        }
        if let Some(hud) = self.hud.as_mut() {
            hud.fps
                .frame_presented(self.machine_clock.elapsed().as_millis() as u32);
        }
        let world_pixels =
            world_readback.map(|copy| copy.and_then(|copy| copy.read(&gpu.rig.device).ok()));
        let pixels = readback.map(|copy| {
            copy.ok_or_else(|| anyhow::anyhow!("this window's surface can't be read"))
                .and_then(|copy| copy.read(&gpu.rig.device))
        });
        match pixels {
            Some(Ok((size, pixels))) => self.save_screenshot(size, &pixels),
            Some(Err(e)) => self.screenshot_failed(&e),
            None => {}
        }
        if let Some(read) = world_pixels {
            let rect = self.world_rect(window);
            let snapshot = read.map(|(size, pixels)| {
                super::save_game::snapshot_of_frame(size, &pixels.to_rgba8(), rect)
            });
            self.snapshot_drawn(snapshot);
        }
    }

    fn save_screenshot(&mut self, size: (u32, u32), pixels: &screenshot::Pixels) {
        let dir = screenshot::user_screenshot_dir();
        let info = self.shot_info(size);
        match screenshot::write_shot(&dir, &info, &screenshot::time_of_day(), size, pixels) {
            Ok(path) => {
                info!("Screenshot saved to {}", path.display());
                self.print_line(&screenshot::saved_line(&path));
            }
            Err(e) => self.screenshot_failed(&e),
        }
    }

    fn screenshot_failed(&mut self, error: &anyhow::Error) {
        warn!("Screenshot failed: {error:#}");
        self.print_line(&screenshot::failed_line(error));
    }

    fn shot_info(&self, size: (u32, u32)) -> screenshot::ShotInfo {
        let argv: Vec<String> = std::env::args().collect();
        let observer = self
            .camera_control
            .observer(&self.observer, self.camera_frame());
        let camera = &self.render_camera;
        let subtitle = self
            .hud
            .as_ref()
            .and_then(|hud| screenshot::newest_subtitle(hud.console_lines.lines()));
        let ui_scale = match self.ui_mode {
            ui_scale::UiScaleMode::Native => None,
            ui_scale::UiScaleMode::Lines768 => Some("768p".to_owned()),
            ui_scale::UiScaleMode::Zoom(percent) => Some(percent.to_string()),
        };
        screenshot::ShotInfo {
            film: self.replay_path.clone(),
            mesh: self.mesh_name.clone(),
            mesh_id: self.mesh_tag.mesh_id.to_string(),
            difficulty: Some(self.sim.engine.difficulty),
            tick: self.sim.current_tick,
            subtitle,
            size,
            observer: [
                observer.x,
                observer.y,
                observer.z,
                observer.facing,
                observer.pitch,
                observer.zoom,
            ],
            view_camera: [
                camera.target[0],
                camera.target[1],
                camera.target[2],
                camera.distance,
                camera.yaw,
                camera.pitch,
            ],
            game_speed: self.game_speed.speed(),
            paused: self.sim_paused,
            selection: self.selected_unit_ids.clone(),
            fraction: self.unit_animator.fraction(),
            sampling: self
                .sampling
                .to_possible_value()
                .map_or_else(String::new, |v| v.get_name().to_owned()),
            fog: self.fog.mode(),
            fog_seconds: self.fog_seconds,
            reflection_soft_edge: self.reflection_soft_edge,
            hover: self.interface.hovered.map(|_| self.current_cursor_pos),
            caps_lock: self.interface.caps_lock.is_some(),
            overhead_map: self
                .minimap
                .as_ref()
                .is_some_and(|mm| mm.map.drawn() && mm.map.state != minimap::MapState::FadingOut),
            ui_scale,
            argv,
            cwd: std::env::current_dir().ok(),
        }
    }
}

pub(crate) struct DialogTargets<'a> {
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
    pub(crate) scaler: &'a mut mandrake_render::InterfaceScaler,
    pub(crate) view: &'a wgpu::TextureView,
    pub(crate) window: (u32, u32),
    pub(crate) format: wgpu::TextureFormat,
}

pub(crate) fn draw_dialogs(
    to: DialogTargets<'_>,
    encoder: &mut wgpu::CommandEncoder,
    (dialogs, filter): (
        ui_scale::UiScale,
        mandrake_view::interface_picture::InterfaceFilter,
    ),
    front_end: &mut dyn DrawInterface,
) {
    let DialogTargets {
        device,
        queue,
        scaler,
        view,
        window,
        format,
    } = to;
    if !(dialogs.is_scaled() && dialogs.window == window) {
        front_end.draw(&mut InterfaceFrame {
            device,
            queue,
            encoder,
            target: view,
            format,
            size: window,
        });
        return;
    }
    let layer = scaler.layer_view(device, dialogs.logical);
    clear_target(
        encoder,
        layer,
        wgpu::Color::TRANSPARENT,
        "Dialog Layer Clear",
    );
    front_end.draw(&mut InterfaceFrame {
        device,
        queue,
        encoder,
        target: layer,
        format,
        size: dialogs.logical,
    });
    scaler.composite(queue, encoder, view, window, filter);
}
