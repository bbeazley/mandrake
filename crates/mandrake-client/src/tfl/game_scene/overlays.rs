use crate::tfl_frame_parts::{self, Part};
use crate::tfl_menu::dialogs::{CANVAS, TflDialogs, TflQuitDialog};
use crate::ui_scale::UiScale;
use mandrake_dialogs::canvas::CanvasFit;
use mandrake_render::{InterfaceScaler, OverlayDraw, OverlayImage, OverlayLayer, OverlayRenderer};
use mandrake_view::interface_picture::InterfaceFilter;

use super::{GameView, Gpu, lap};

pub(in crate::tfl) struct HudGpu {
    pub(super) overlay: OverlayRenderer,
    pub(super) images: Vec<crate::hud::OverlayImageSlot>,
    pub(super) scaler: InterfaceScaler,
    pub(super) scaled_content: Vec<[i32; 4]>,
    pub(super) fps: crate::hud::FpsOverlay,
    pub(super) minimap: crate::minimap::MinimapImages,
    pub(super) minimap_revision: Option<u64>,
    pub(super) replay_hud_renderer: crate::replay_hud::ReplayHudRenderer,
    pub(super) broadcast_hud_renderer: crate::replay_hud::BroadcastHudRenderer,
    pub(super) dev_console_renderer: crate::dev_console::DevConsoleRenderer,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::tfl) fn draw_hud(
    gpu: &Gpu<'_>,
    game: &mut GameView,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    size: (u32, u32),
    now_ms: u32,
    parts: &mut Option<tfl_frame_parts::FrameParts>,
    dev_console: &crate::dev_console::DevConsole,
) {
    let paused = game.paused;
    let trading = game.modeless_rect();
    let now = match game.live.as_ref() {
        Some(live) => u64::from(live.game.tick()),
        None => game.replay.as_ref().map_or(0, |r| u64::from(r.tick())),
    };
    let spectator_status = game.spectator_status();
    let clean_obs = game.broadcast_clean_obs();
    let map_id = game.map.mesh.mesh_id.as_str();
    let Some(hud) = game.hud.as_mut() else {
        return;
    };
    hud.set_paused(paused);
    hud.set_trading(trading.map(|r| untr_drop(r, gpu.ui)));
    let ui = gpu.ui;
    let logical = (ui.logical.0 as i32, ui.logical.1 as i32);
    hud.fps.frame_presented(now_ms);
    let HudGpu {
        overlay,
        images,
        scaler,
        scaled_content,
        fps,
        minimap,
        minimap_revision,
        replay_hud_renderer,
        broadcast_hud_renderer,
        dev_console_renderer,
    } = game.hud_gpu.get_or_insert_with(|| HudGpu {
        overlay: OverlayRenderer::new(gpu.device, gpu.interface_format),
        images: Vec::new(),
        scaler: InterfaceScaler::new(gpu.device, gpu.interface_format),
        scaled_content: Vec::new(),
        fps: crate::hud::FpsOverlay::default(),
        minimap: Default::default(),
        minimap_revision: None,
        replay_hud_renderer: crate::replay_hud::ReplayHudRenderer::new(),
        broadcast_hud_renderer: crate::replay_hud::BroadcastHudRenderer::new(),
        dev_console_renderer: crate::dev_console::DevConsoleRenderer::new(),
    });
    overlay.begin_frame();
    scaler.begin_frame();
    let fps_frame = hud.view_frame(logical);
    let mut fps_buf = [0u8; 32];
    let fps_text = hud.fps.write_text(&mut fps_buf);
    fps.update(
        overlay,
        gpu.device,
        gpu.queue,
        fps_text,
        fps_frame,
        |text| hud.fps_image(logical, text),
    );
    let map_draws = if let Some(scene) = game.scene.as_mut() {
        let ground_version = scene.ground_version();
        let camera = &game.interp.render_camera;
        hud.map_frame_cached(logical, size, camera, ground_version, || {
            scene.view_outline_cached(camera, size)
        })
        .map(|(frame, map, revision)| {
            if *minimap_revision != Some(revision) {
                minimap.update(overlay, gpu.device, gpu.queue, map);
                *minimap_revision = Some(revision);
            }
            minimap.draws(frame)
        })
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    let broadcast_hud = spectator_status.as_ref().and_then(|status| {
        game.broadcast_hud
            .as_ref()
            .filter(|b| b.state.is_hud_drawn())
            .map(|b| (b, status))
    });
    let replay_theater = game
        .live
        .is_none()
        .then(|| game.film.theater.as_ref().filter(|t| t.state.visible))
        .flatten();
    let replay_prompt_tags =
        (replay_theater.is_some() || broadcast_hud.is_some() || dev_console.is_open())
            .then(|| hud.prompt_tags())
            .flatten();
    let top_bar_height = if dev_console.is_open() {
        hud.bar_rect(logical).map_or(0, |r| r.bottom.max(0))
    } else {
        0
    };
    let layers = if clean_obs {
        Vec::new()
    } else {
        hud.layers(logical, now)
    };
    let map_draws = if clean_obs { Vec::new() } else { map_draws };
    lap(parts, Part::HudLayers);
    encode_hud_layers_and_overlays(
        gpu,
        HudEncodeState {
            overlay,
            images,
            scaler,
            scaled_content,
            fps,
            replay_hud_renderer,
            broadcast_hud_renderer,
            dev_console_renderer,
        },
        encoder,
        target,
        size,
        logical,
        now_ms,
        map_id,
        top_bar_height,
        clean_obs,
        map_draws,
        &layers,
        replay_theater,
        broadcast_hud,
        replay_prompt_tags.as_ref(),
        dev_console,
    );
    lap(parts, Part::HudUpload);
}

struct HudEncodeState<'a> {
    overlay: &'a mut OverlayRenderer,
    images: &'a mut Vec<crate::hud::OverlayImageSlot>,
    scaler: &'a mut InterfaceScaler,
    scaled_content: &'a mut Vec<[i32; 4]>,
    fps: &'a crate::hud::FpsOverlay,
    replay_hud_renderer: &'a mut crate::replay_hud::ReplayHudRenderer,
    broadcast_hud_renderer: &'a mut crate::replay_hud::BroadcastHudRenderer,
    dev_console_renderer: &'a mut crate::dev_console::DevConsoleRenderer,
}

#[allow(clippy::too_many_arguments)]
fn encode_hud_layers_and_overlays(
    gpu: &Gpu<'_>,
    state: HudEncodeState<'_>,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    size: (u32, u32),
    logical: (i32, i32),
    now_ms: u32,
    map_id: &str,
    top_bar_height: i32,
    clean_obs: bool,
    map_draws: Vec<OverlayDraw<'_>>,
    layers: &[crate::tfl_hud::TflHudLayer<'_>],
    replay_theater: Option<&crate::replay_hud::ReplayTheater<mandrake_tfl_sim::TflSimCheckpoint>>,
    broadcast_hud: Option<(
        &crate::replay_hud::BroadcastSessionData,
        &crate::spectator::SpectatorStatus,
    )>,
    replay_prompt_tags: Option<&crate::command_bar::PromptTags>,
    dev_console: &crate::dev_console::DevConsole,
) {
    let HudEncodeState {
        overlay,
        images,
        scaler,
        scaled_content,
        fps,
        replay_hud_renderer,
        broadcast_hud_renderer,
        dev_console_renderer,
    } = state;
    images.resize_with(layers.len().max(images.len()), Default::default);
    for (slot, l) in images.iter_mut().zip(layers) {
        slot.sync(
            overlay,
            gpu.device,
            gpu.queue,
            l.revision,
            (l.image.width as u32, l.image.height as u32),
            || l.rgba(),
        );
    }
    let map_box = map_draws.iter().map(|d| d.dst).reduce(|a, b| {
        let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
        let (x1, y1) = (
            (a[0] + a[2]).max(b[0] + b[2]),
            (a[1] + a[3]).max(b[1] + b[3]),
        );
        [x0, y0, x1 - x0, y1 - y0]
    });
    let map_count = map_draws.len();
    if let Some(theater) = replay_theater {
        let (font, locale) =
            replay_prompt_tags.map_or((None, None), |t| (Some(&t.family), Some(&t.locale)));
        replay_hud_renderer.update(
            overlay,
            gpu.device,
            gpu.queue,
            logical.0,
            logical.1,
            &theater.state,
            &theater.stats,
            &theater.kill_feed,
            font,
            locale,
        );
    }
    if let Some((broadcast, status)) = broadcast_hud {
        let (font, locale) =
            replay_prompt_tags.map_or((None, None), |t| (Some(&t.family), Some(&t.locale)));
        broadcast_hud_renderer.update(
            overlay,
            gpu.device,
            gpu.queue,
            logical.0,
            logical.1,
            &broadcast.state,
            status,
            &broadcast.stats,
            &broadcast.kill_feed,
            font,
            locale,
        );
    }
    if dev_console.is_open() {
        let (font, locale) =
            replay_prompt_tags.map_or((None, None), |t| (Some(&t.family), Some(&t.locale)));
        dev_console_renderer.update(
            overlay,
            gpu.device,
            gpu.queue,
            logical.0,
            logical.1,
            top_bar_height,
            dev_console,
            crate::dev_console::ConsoleStatus::new("TFL", map_id),
            font,
            locale,
        );
    }
    let replay_draws = replay_theater
        .map(|theater| {
            replay_hud_renderer.draws(logical.0, logical.1, &theater.state, &theater.stats)
        })
        .unwrap_or_default();
    let broadcast_draws = broadcast_hud
        .map(|(broadcast, status)| {
            broadcast_hud_renderer.draws(
                logical.0,
                logical.1,
                &broadcast.state,
                status,
                &broadcast.stats,
                &broadcast.kill_feed,
            )
        })
        .unwrap_or_default();
    let console_draws = dev_console_renderer.draws(
        dev_console,
        crate::dev_console::DevConsole::cursor_blink_visible(u64::from(now_ms)),
    );
    let fps_draw = (!clean_obs).then(|| fps.draw()).flatten();
    let draws: Vec<_> = map_draws
        .into_iter()
        .chain(images.iter().zip(layers).filter_map(|(slot, l)| {
            let image = slot.image()?;
            Some(OverlayDraw::at(l.layer, image, l.x, l.y, l.alpha))
        }))
        .chain(fps_draw)
        .chain(replay_draws)
        .chain(broadcast_draws)
        .chain(console_draws)
        .collect();
    encode_hud_overlay(
        gpu,
        overlay,
        scaler,
        scaled_content,
        encoder,
        target,
        size,
        map_box,
        map_count,
        &draws,
    );
}

#[allow(clippy::too_many_arguments)]
fn encode_hud_overlay(
    gpu: &Gpu<'_>,
    overlay: &mut OverlayRenderer,
    scaler: &mut InterfaceScaler,
    scaled_content: &mut Vec<[i32; 4]>,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    size: (u32, u32),
    map_box: Option<[i32; 4]>,
    map_count: usize,
    draws: &[OverlayDraw<'_>],
) {
    let ui = gpu.ui;
    if !ui.is_scaled() {
        overlay.encode(gpu.device, gpu.queue, encoder, target, size, draws);
    } else if scaler.cached_layer_content(ui.logical, draws).is_some() {
        scaler.composite_content(
            gpu.queue,
            encoder,
            target,
            size,
            gpu.ui_filter,
            scaled_content,
        );
    } else {
        let layer = scaler.layer_view(gpu.device, ui.logical);
        overlay.encode_cleared(gpu.device, gpu.queue, encoder, layer, ui.logical, draws);
        scaler.set_layer_cache(draws);
        scaled_content.clear();
        if let Some(b) = map_box {
            scaled_content.push(b);
        }
        scaled_content.extend(draws[map_count..].iter().map(|d| d.dst));
        scaler.composite_content(
            gpu.queue,
            encoder,
            target,
            size,
            gpu.ui_filter,
            scaled_content,
        );
    }
}

pub(crate) struct LiveGpu {
    pub(super) dialog_overlay: OverlayRenderer,
    pub(super) dialog: Option<OverlayImage>,
    pub(super) revision: u64,
    pub(super) scaler: InterfaceScaler,
}

pub(in crate::tfl) fn untr_drop(rect: [i32; 4], ui: UiScale) -> i32 {
    let fit = untr_fit(ui);
    let bottom = f64::from(fit.origin.1) + f64::from(rect[1] + rect[3]) * fit.factor;
    (bottom * f64::from(ui.logical.1) / f64::from(ui.window.1.max(1)))
        .ceil()
        .max(0.0) as i32
}

pub(crate) fn quit_fit(quit: Option<&TflQuitDialog>, ui: UiScale) -> CanvasFit {
    if quit.is_some_and(|q| q.modeless_rect().is_some()) {
        untr_fit(ui)
    } else {
        quit_dialog_fit(ui)
    }
}

pub(crate) fn untr_fit(ui: UiScale) -> CanvasFit {
    let mut fit = quit_dialog_fit(ui);
    fit.origin.1 = 0;
    fit
}

pub(crate) fn quit_dialog_fit(ui: UiScale) -> CanvasFit {
    crate::ui_scale::dialog_fit(ui, CANVAS)
}

impl LiveGpu {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        Self {
            dialog_overlay: OverlayRenderer::new(device, format),
            dialog: None,
            revision: u64::MAX,
            scaler: InterfaceScaler::new(device, format),
        }
    }

    pub(crate) fn draw_quit(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        quit: &TflQuitDialog,
        encoder: &mut wgpu::CommandEncoder,
        (target, size): (&wgpu::TextureView, (u32, u32)),
        (filter, ui): (InterfaceFilter, UiScale),
    ) {
        let Self {
            dialog_overlay,
            dialog,
            revision,
            scaler,
        } = self;
        dialog_overlay.begin_frame();
        scaler.begin_frame();
        if *revision != quit.revision() {
            let rgba = quit.canvas().to_rgba();
            match dialog.as_ref() {
                Some(i) => OverlayRenderer::update_image(queue, i, &rgba),
                None => {
                    *dialog =
                        Some(dialog_overlay.create_image(device, queue, CANVAS.0, CANVAS.1, &rgba));
                }
            }
            *revision = quit.revision();
        }
        if let Some(i) = dialog.as_ref() {
            let b = quit.bounds();
            let mut draw = OverlayDraw::at(OverlayLayer::Dialog, i, b.left, b.top, 0xff);
            draw.src = [b.left, b.top, b.right - b.left, b.bottom - b.top];
            draw.dst = draw.src;
            let layer = scaler.layer_view(device, CANVAS);
            dialog_overlay.encode_cleared(device, queue, encoder, layer, CANVAS, &[draw]);
            let fit = quit_fit(Some(quit), ui);
            scaler.composite_into(
                queue,
                encoder,
                target,
                Some([fit.origin.0, fit.origin.1, fit.size.0, fit.size.1]),
                size,
                filter,
            );
        }
    }

    pub(crate) fn draw_report(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        dialogs: &mut TflDialogs,
        encoder: &mut wgpu::CommandEncoder,
        (target, size): (&wgpu::TextureView, (u32, u32)),
        (filter, ui): (InterfaceFilter, UiScale),
    ) {
        let Some(b) = dialogs.stack().iter().map(|d| d.bounds()).reduce(|a, b| {
            mandrake_tag::Rect::new(
                a.top.min(b.top),
                a.left.min(b.left),
                a.bottom.max(b.bottom),
                a.right.max(b.right),
            )
        }) else {
            return;
        };
        let Self {
            dialog_overlay,
            dialog,
            revision,
            scaler,
        } = self;
        dialog_overlay.begin_frame();
        scaler.begin_frame();
        let canvas = dialogs.menu_canvas();
        if *revision != canvas.revision {
            let rgba = canvas.canvas.to_rgba();
            match dialog.as_ref() {
                Some(i) => OverlayRenderer::update_image(queue, i, &rgba),
                None => {
                    *dialog =
                        Some(dialog_overlay.create_image(device, queue, CANVAS.0, CANVAS.1, &rgba));
                }
            }
            *revision = canvas.revision;
        }
        let Some(i) = dialog.as_ref() else {
            return;
        };
        let mut draw = OverlayDraw::at(OverlayLayer::Dialog, i, b.left, b.top, 0xff);
        draw.src = [b.left, b.top, b.right - b.left, b.bottom - b.top];
        draw.dst = draw.src;
        let layer = scaler.layer_view(device, CANVAS);
        dialog_overlay.encode_cleared(device, queue, encoder, layer, CANVAS, &[draw]);
        let fit = quit_dialog_fit(ui);
        scaler.composite_into(
            queue,
            encoder,
            target,
            Some([fit.origin.0, fit.origin.1, fit.size.0, fit.size.1]),
            size,
            filter,
        );
    }
}
