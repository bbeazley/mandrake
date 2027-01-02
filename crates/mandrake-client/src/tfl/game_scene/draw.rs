use crate::app::game_scene::SceneFrame;
use crate::app::shell_game::LoadFlow;
use crate::carnage_report::EndStage;
use crate::move_marker::LocalSprite;
use crate::object_history::FRACTION_ONE;
use crate::render_passes::WorldTargets;
use crate::tfl_frame_parts::Part;
use crate::tfl_game::TflReplay;
use crate::tfl_hud::TflHud;
use crate::tfl_input;
use mandrake_render::RenderPipelineConfig;
use mandrake_view::selection::state::{CapsLock, HoverPick};

use super::super::scene::{TflFrame, TflMarkers, TflScene};
use super::super::shell::{TflApp, draw_menus, draw_quit};
use super::{GameView, Gpu, LiveGpu, draw_hud, end_stage, lap, report_follows};

impl TflApp {
    pub(in crate::tfl) fn step_draw_state(&mut self) -> (f32, f32) {
        if self
            .game
            .as_ref()
            .is_some_and(|g| g.save.end.finished(self.load_clock()))
        {
            self.finish_game();
        }
        let had_game = self.game.is_some();
        self.step_load();
        self.tick();
        if had_game && self.game.is_none() && matches!(self.load, LoadFlow::Idle) {
            self.step_load();
        }
        let fade = self.load.alpha(self.load_clock());
        let end_fade = match self.game.as_mut() {
            Some(g) => {
                let stage = end_stage(g.replay.as_ref(), g.film.end_tick);
                if stage != EndStage::Playing && !g.save.end_announced {
                    g.save.end_announced = true;
                    println!(
                        "TFL game: the end at tick {}: {stage:?}",
                        g.replay.as_ref().map_or(0, TflReplay::tick)
                    );
                }
                g.save
                    .end
                    .update(stage, self.started.elapsed().as_secs_f64());
                if self.menus.is_some() && report_follows(g) {
                    0.0
                } else {
                    g.save.end.alpha()
                }
            }
            None => 0.0,
        };
        (fade.max(end_fade), end_fade)
    }

    fn begin_frame_parts(&mut self, frame: &SceneFrame<'_>) {
        let Some(p) = self.parts.as_mut() else {
            return;
        };
        if self.game.is_none() {
            p.restart();
        }
        p.begin();
        if p.waits() {
            let _ = frame.device.poll(wgpu::PollType::wait_indefinitely());
        }
        p.lap(Part::GpuWait);
        if p.done() {
            let what = match self.game.as_ref() {
                Some(g) if g.live.is_some() => "live game",
                Some(g) if g.replay.is_some() => "film",
                _ => "map",
            };
            p.print(frame.size, what);
            self.parts = None;
            self.exit = true;
        }
    }

    #[allow(unused_mut)]
    pub(in crate::tfl) fn draw(&mut self, mut frame: SceneFrame<'_>) {
        self.size = frame.size;
        self.ui = Some(frame.ui);
        #[cfg(not(target_arch = "wasm32"))]
        if self.step_sprite_cache_gen(&mut frame) {
            return;
        }
        self.begin_frame_parts(&frame);
        let (fade, end_fade) = self.step_draw_state();
        lap(&mut self.parts, Part::Tick);
        let size = frame.size;
        let gpu = Gpu {
            device: frame.device,
            queue: frame.queue,
            interface_format: frame.formats.interface,
            ui: frame.ui,
            ui_filter: frame.ui.filter(self.ui_filter).into(),
            menu_filter: self.menu_filter,
        };
        let encoder = frame.encoder;
        let interface = frame.interface;
        let now_ms = self.started.elapsed().as_millis() as u32;
        let caps_lock = self.caps_lock();
        let restoring = self
            .game
            .as_ref()
            .is_some_and(|g| g.save.restoring.is_some());
        self.snapshot_read(&gpu, size);
        let film_report = self
            .menus
            .as_ref()
            .is_some_and(|m| matches!(m.session.screen(), mandrake_session::Screen::FilmReport(_)));
        if !film_report || self.game.is_some() {
            self.report_backdrop = None;
        }
        let backdrop = self.report_backdrop.is_some();
        if backdrop {
            self.game = self.report_backdrop.take();
        }
        if restoring && self.menus.is_some() {
            if let Some(menus) = self.menus.as_mut() {
                draw_menus(&gpu, menus, encoder, interface, size, self.cutscene_filter);
            }
        } else if self.game.is_some() {
            self.draw_world_scene(
                &gpu,
                encoder,
                frame.color,
                interface,
                frame.formats.scene,
                frame.flush_streaming,
                size,
                now_ms,
                caps_lock,
            );
        } else if let Some(menus) = self.menus.as_mut() {
            draw_menus(&gpu, menus, encoder, interface, size, self.cutscene_filter);
        }
        self.finish_frame_overlays(&gpu, encoder, interface, size, fade, end_fade, backdrop);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_world_scene(
        &mut self,
        gpu: &Gpu<'_>,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        interface: &wgpu::TextureView,
        scene_format: wgpu::TextureFormat,
        flush_streaming: bool,
        size: (u32, u32),
        now_ms: u32,
        caps_lock: Option<CapsLock>,
    ) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        let scene_scale = mandrake_render::SceneScaleTarget::ensure(
            &mut self.scene_scale,
            gpu.device,
            size,
            self.view.resolution_scale,
            scene_format,
            gpu.interface_format,
        );
        let scene_size = scene_scale.map_or(size, mandrake_render::SceneScaleTarget::size);
        let depth = match scene_scale {
            Some(scaled) => scaled.depth_view(),
            None => {
                if self.depth.as_ref().is_none_or(|(s, _)| *s != size) {
                    let view = crate::render_passes::create_depth_view(gpu.device, size.0, size.1);
                    self.depth = Some((size, view));
                }
                let Some((_, depth)) = self.depth.as_ref() else {
                    return;
                };
                depth
            }
        };
        let shared_water = self
            .water_pipelines
            .get_or_insert_with(|| mandrake_render::water::SharedWaterPipelines::new(gpu.device))
            .clone();
        ensure_tfl_scene(game, gpu, size, scene_format, shared_water);
        let markers = compute_hover_and_markers(
            game,
            self.mouse,
            self.dev_console.is_open(),
            size,
            scene_size,
            now_ms,
            caps_lock,
        );
        let Some(scene) = game.scene.as_mut() else {
            return;
        };
        scene.set_markers(
            game.hud.as_ref().and_then(TflHud::interface_colors),
            markers,
        );
        prepare_and_encode_world(
            game,
            gpu,
            encoder,
            color,
            interface,
            depth,
            scene_scale,
            scene_size,
            flush_streaming,
            &mut self.parts,
        );
        let now_ms = self.started.elapsed().as_millis() as u32;
        self.update_volume_and_hud_keys(now_ms);
        let Some(game) = self.game.as_mut() else {
            return;
        };
        game.sync_replay_theater_for_render();
        game.sync_broadcast_hud_for_render();
        draw_hud(
            gpu,
            game,
            encoder,
            interface,
            size,
            now_ms,
            &mut self.parts,
            &self.dev_console,
        );
        draw_quit(gpu, game, encoder, interface, size);
        lap(&mut self.parts, Part::Live);
    }

    fn update_volume_and_hud_keys(&mut self, now_ms: u32) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        let down = self.keys.is_down(crate::audio_out::VOLUME_DOWN_KEY);
        let up = self.keys.is_down(crate::audio_out::VOLUME_UP_KEY);
        let shift = self.keys.is_down(crate::controls::MythKey::SHIFT);
        let current = self
            .audio
            .as_ref()
            .map_or(0.0, crate::audio_out::AudioLink::master_volume);
        if let Some(adj) = game.volume_adjust.update(down, up, shift, current, now_ms) {
            let feedback = if let Some(audio) = self.audio.as_ref() {
                audio.set_master_volume(adj.volume);
                Some(adj)
            } else {
                None
            };
            if let Some(hud) = game.hud.as_mut() {
                hud.show_volume_popup(feedback, game.speed.polls());
            }
        }
        let is_spectator = game.spectator_status().is_some();
        if let Some(hud) = game.hud.as_mut() {
            hud.set_held_keys_with_spectator(
                &self.controls,
                &self.keys,
                self.caps_lock_key.is_down(),
                is_spectator,
            );
            hud.update_speed_popup(game.speed.polls());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_frame_overlays(
        &mut self,
        gpu: &Gpu<'_>,
        encoder: &mut wgpu::CommandEncoder,
        interface: &wgpu::TextureView,
        size: (u32, u32),
        fade: f32,
        end_fade: f32,
        backdrop: bool,
    ) {
        if backdrop {
            self.report_backdrop = self.game.take();
            if let (Some(game), Some(menus)) = (self.report_backdrop.as_mut(), self.menus.as_mut())
            {
                let report_gpu = game
                    .overlays
                    .quit_gpu
                    .get_or_insert_with(|| LiveGpu::new(gpu.device, gpu.interface_format));
                report_gpu.draw_report(
                    (gpu.device, gpu.queue),
                    &mut menus.dialogs,
                    encoder,
                    (interface, size),
                    (gpu.menu_filter, gpu.ui),
                );
            }
        }
        if fade > 0.0 {
            self.fade
                .get_or_insert_with(|| {
                    mandrake_render::ScreenFade::new(gpu.device, gpu.interface_format)
                })
                .encode(encoder, interface, fade);
        }
        let now = self.load_clock();
        self.load.frame_drawn(now);
        if let Some(g) = self.game.as_mut() {
            g.save.end.frame_presented(end_fade);
        }
        let movie = self.menus.as_ref().is_some_and(|m| m.movie.is_some());
        if let (Some(cursor), Some(at), false, false) = (
            self.cursor.as_mut(),
            self.mouse,
            movie,
            self.dev_console.is_open(),
        ) {
            cursor.draw(
                gpu.device,
                gpu.queue,
                gpu.interface_format,
                encoder,
                interface,
                &gpu.ui,
                at,
                gpu.ui_filter,
            );
        }
        lap(&mut self.parts, Part::Cursor);
    }
}

fn ensure_tfl_scene(
    game: &mut GameView,
    gpu: &Gpu<'_>,
    size: (u32, u32),
    scene_format: wgpu::TextureFormat,
    shared_water: mandrake_render::water::SharedWaterPipelines,
) {
    game.scene.get_or_insert_with(|| {
        let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::TflSceneNew);
        let mut scene = TflScene::new(
            gpu.device,
            gpu.queue,
            &RenderPipelineConfig {
                width: size.0,
                height: size.1,
                target_format: scene_format,
                depth_format: Some(wgpu::TextureFormat::Depth32Float),
            },
            gpu.interface_format,
            &game.map,
            game.replay.as_ref(),
        );
        scene.set_shared_water_pipelines(shared_water);
        if let Some(look) = game.look.take() {
            scene.set_look(look);
        }
        scene.enqueue_deferred_detail(gpu.device, &game.map);
        scene.set_frame_per_prepare();
        scene
    });
}

#[allow(clippy::too_many_arguments)]
fn compute_hover_and_markers(
    game: &mut GameView,
    mouse: Option<(i32, i32)>,
    console_open: bool,
    size: (u32, u32),
    scene_size: (u32, u32),
    now_ms: u32,
    caps_lock: Option<CapsLock>,
) -> TflMarkers {
    let sim = game.replay.as_ref().and_then(TflReplay::sim);
    let selection = game
        .live
        .as_ref()
        .map(|l| &l.selection)
        .or_else(|| game.film.ui.as_ref().map(|f| &f.selection));
    let framed_monsters = selection
        .map(tfl_input::TflSelection::framed_monsters)
        .unwrap_or_default();
    let hovered = match sim {
        Some(_) if game.interp.hover_frames => {
            let pointer = mouse.filter(|_| {
                !console_open
                    && game
                        .overlays
                        .quit
                        .as_ref()
                        .is_none_or(|q| q.modeless_rect().is_some())
            });
            let (camera, fraction) = if game.interp.smooth {
                (&game.interp.render_camera, game.interp.fraction)
            } else {
                (&game.camera, FRACTION_ONE)
            };
            let replay = game.replay.as_ref();
            let mesh = &game.map.mesh;
            let scene = game.scene.as_mut();
            game.interp.hover.update(now_ms, pointer.is_some(), || {
                let world = match (replay, scene) {
                    (Some(r), Some(s)) => s.cached_live_pick_view(r, fraction),
                    _ => Default::default(),
                };
                let view = tfl_input::View {
                    camera,
                    size,
                    mesh,
                    world: &world,
                    models: None,
                };
                let slot = tfl_input::monster_under(&view, pointer?)?;
                Some(HoverPick {
                    id: slot as u32,
                    selected: framed_monsters.contains(&slot),
                    monster: true,
                })
            });
            game.interp.hover.hovered().map(|s| s as usize)
        }
        _ => None,
    };
    let ground_sprites = game
        .live
        .as_ref()
        .map_or(&[][..], |l| l.local_sprites.drawn(l.game_time));
    let mut markers = tfl_markers_with(
        selection,
        sim,
        &framed_monsters,
        ground_sprites,
        hovered,
        caps_lock,
    );
    if let Some(band) = markers.band {
        markers.band = Some(crate::render_passes::scale_pixel_rect(
            band, size, scene_size,
        ));
    }
    markers
}

#[allow(clippy::too_many_arguments)]
fn prepare_and_encode_world(
    game: &mut GameView,
    gpu: &Gpu<'_>,
    encoder: &mut wgpu::CommandEncoder,
    color: &wgpu::TextureView,
    interface: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    scene_scale: Option<&mandrake_render::SceneScaleTarget>,
    scene_size: (u32, u32),
    flush_streaming: bool,
    parts: &mut Option<crate::tfl_frame_parts::FrameParts>,
) {
    let Some(scene) = game.scene.as_mut() else {
        return;
    };
    scene.set_view_size(scene_size);
    scene.set_glide(game.interp.smooth);
    {
        let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::TflPrepare);
        if flush_streaming || (game.save.snapshots.wanted() && game.save.snapshot_copy.is_none()) {
            scene.drain_streaming_sync(gpu.device, gpu.queue);
        }
        scene.prepare_changed(
            gpu.device,
            gpu.queue,
            &game.map,
            game.replay.as_ref(),
            &game.interp.render_camera,
            game.world,
            game.interp.fraction,
        );
    }
    if let Some(replay) = game.replay.as_mut() {
        let (stains, marks, orders, starts) = scene.consumed();
        replay.trim_consumed(stains, marks, orders, starts);
    }
    lap(parts, Part::Prepare);
    let world_targets = match scene_scale {
        Some(scaled) => WorldTargets {
            color: scaled.color_view(),
            interface: scaled.interface_view(),
            depth: scaled.depth_view(),
            color_texture: Some(scaled.color_texture()),
        },
        None => WorldTargets {
            color,
            interface,
            depth,
            color_texture: Some(color.texture()),
        },
    };
    {
        let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::TflEncode);
        scene.encode(
            gpu.device,
            gpu.queue,
            encoder,
            &world_targets,
            scene_size,
            &game.interp.render_camera,
        );
        if let Some(scaled) = scene_scale {
            scaled.blit(encoder, color);
        }
    }
    if game.save.snapshots.wanted() && game.save.snapshot_copy.is_none() {
        game.save.snapshot_copy = Some(crate::screenshot::Readback::encode(
            gpu.device,
            encoder,
            color.texture(),
        ));
    }
    lap(parts, Part::Encode);
}

pub(crate) fn tfl_markers(
    selection: Option<&tfl_input::TflSelection>,
    sim: Option<&mandrake_tfl_sim::TflSim>,
    ground: &[LocalSprite],
    hovered: Option<usize>,
    caps_lock: Option<CapsLock>,
) -> TflMarkers {
    let monsters = selection
        .map(tfl_input::TflSelection::framed_monsters)
        .unwrap_or_default();
    tfl_markers_with(selection, sim, &monsters, ground, hovered, caps_lock)
}

pub(in crate::tfl) fn tfl_markers_with(
    selection: Option<&tfl_input::TflSelection>,
    sim: Option<&mandrake_tfl_sim::TflSim>,
    monsters: &[usize],
    ground: &[LocalSprite],
    hovered: Option<usize>,
    caps_lock: Option<CapsLock>,
) -> TflMarkers {
    let mut framed = Vec::new();
    if let Some(sim) = sim {
        for &slot in monsters {
            if let Some(m) = sim.monsters.get(slot) {
                framed.push(TflFrame {
                    object: m.object,
                    monster: true,
                    hovered_only: false,
                    frame: true,
                });
            }
        }
        if let Some(object) = selection.and_then(tfl_input::TflSelection::framed_object)
            && sim.objects.get(object).is_some_and(|o| o.identifier != 0)
        {
            framed.push(TflFrame {
                object,
                monster: false,
                hovered_only: false,
                frame: true,
            });
        }
        if let Some(slot) = hovered.filter(|s| !monsters.contains(s) && tfl_input::live(sim, *s))
            && let Some(m) = sim.monsters.get(slot)
        {
            framed.push(TflFrame {
                object: m.object,
                monster: true,
                hovered_only: true,
                frame: true,
            });
        }
        if let Some(mode) = caps_lock {
            let hovered = hovered.filter(|s| tfl_input::live(sim, *s));
            let mut is_framed = vec![false; sim.monsters.len()];
            for &slot in monsters {
                if let Some(flag) = is_framed.get_mut(slot) {
                    *flag = true;
                }
            }
            for (slot, &already_framed) in is_framed.iter().enumerate() {
                if already_framed || hovered == Some(slot) || !tfl_input::live(sim, slot) {
                    continue;
                }
                if let Some(frame) = caps_lock_frame(sim, slot, mode) {
                    framed.push(frame);
                }
            }
        }
    }
    TflMarkers {
        framed,
        band: selection.and_then(|s| s.band),
        gesture: selection.and_then(|s| s.gesture.clone()),
        ground: ground.to_vec(),
    }
}

pub(crate) fn caps_lock_frame(
    sim: &mandrake_tfl_sim::TflSim,
    slot: usize,
    mode: CapsLock,
) -> Option<TflFrame> {
    use mandrake_view::selection::state as st;
    let m = sim.monsters.get(slot)?;
    let local_team = sim.local_team().ok().flatten().unwrap_or(-1);
    let context = st::GameContext {
        game_mode: u16::from(sim.game_mode == 1),
        ..st::GameContext::single_player(local_team, crate::tfl_live::LOCAL_PLAYER as i8)
    };
    let alliances = st::Alliances::new(16);
    let monster = st::MonsterInterface {
        team: m.team as i8,
        player: m.player,
        flags: 0,
        flags8: 0,
        definition_flags: 0,
        definition_class: 0,
    };
    let state = st::overlay_state(
        &context,
        &alliances,
        st::OverlayObject {
            flags: 0,
            monster: Some(&monster),
        },
        Some(mode),
    )?;
    Some(TflFrame {
        object: m.object,
        monster: true,
        hovered_only: true,
        frame: state.frame,
    })
}
