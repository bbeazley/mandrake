use std::path::PathBuf;
use std::time::Duration;

use mandrake_common::FourCC;
use winit::event::{ElementState, WindowEvent};

use crate::app::game_scene::{FrameScene, GameScene};
use crate::args::Args;
use crate::clock::Instant;
use crate::controls::Controls;
use crate::ui_scale::{UiScale, UiScaleMode};

use super::frame_budget::M3FrameBudget;
use super::game_scene::*;
use super::map::M3Map;
use clap::Parser;
use mandrake_tag::TagArchive;
use mandrake_tag::m3::M3MeshTag;
use mandrake_view::m3::M3GlobalLight;

pub(super) fn synthetic_m3_map(submesh_w: u16, submesh_h: u16) -> M3Map {
    let cell_count = usize::from(submesh_w) * 32 * usize::from(submesh_h) * 32;
    let cell_bytes = cell_count * 32;
    let mut raw = vec![0u8; M3MeshTag::HEADER_SIZE + cell_bytes];
    raw[0x08..0x0a].copy_from_slice(&submesh_w.to_be_bytes());
    raw[0x0a..0x0c].copy_from_slice(&submesh_h.to_be_bytes());
    raw[0x18..0x1c].copy_from_slice(&(M3MeshTag::HEADER_SIZE as u32).to_be_bytes());
    raw[0x1c..0x20].copy_from_slice(&(cell_bytes as u32).to_be_bytes());
    for i in 0..cell_count {
        let off = M3MeshTag::HEADER_SIZE + i * 32;
        raw[off..off + 2].copy_from_slice(&512i16.to_be_bytes());
    }
    let mut mesh = M3MeshTag::from_bytes(&raw).expect("valid synthetic M3 mesh");
    mesh.mesh.mesh_id = FourCC::new(*b"01yu");
    mesh.header.edge_margins = [4, 6, 4, 6];
    M3Map {
        archive: TagArchive::from_tfl_tags("test", Vec::new()),
        mesh,
        mesh_name: "Synthetic M3".to_owned(),
        light: M3GlobalLight::default(),
        film: None,
        game_dir: PathBuf::new(),
    }
}

#[test]
fn wheel_notches_accumulates_pixel_delta_and_cycles_presets() {
    use winit::dpi::PhysicalPosition;
    use winit::event::{DeviceId, MouseScrollDelta, TouchPhase};

    let args = Args::parse_from(["mandrake", "--game", "myth3"]);
    let mut controls = Controls::default();
    controls.options.mouse_wheel = crate::controls::MouseWheel::CyclePresets;
    let mut app = M3WindowApp::new(args, synthetic_m3_map(2, 1), controls, None, None);
    app.input.control_groups[0] = vec![10];
    app.input.control_groups[2] = vec![20];
    app.input.control_groups[4] = vec![30];

    let send_pixels = |app: &mut M3WindowApp, y: f64| {
        app.window_event(
            &WindowEvent::MouseWheel {
                device_id: DeviceId::dummy(),
                delta: MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, y)),
                phase: TouchPhase::Moved,
            },
            (1280, 960),
        );
    };

    send_pixels(&mut app, 20.0);
    assert_eq!(app.hud_sync.hud_state.active_unit_set, None);

    send_pixels(&mut app, 20.0);
    assert_eq!(app.hud_sync.hud_state.active_unit_set, Some(1));

    send_pixels(&mut app, 40.0);
    assert_eq!(app.hud_sync.hud_state.active_unit_set, Some(3));

    send_pixels(&mut app, -40.0);
    assert_eq!(app.hud_sync.hud_state.active_unit_set, Some(1));

    send_pixels(&mut app, 25.0);
    app.window_event(&WindowEvent::Focused(false), (1280, 960));
    send_pixels(&mut app, 25.0);
    assert_eq!(app.hud_sync.hud_state.active_unit_set, Some(1));
}

#[test]
fn screenshot_notice_comes_from_print_line_not_keypress() {
    let args = Args::parse_from(["mandrake", "--game", "myth3"]);
    let mut app = M3WindowApp::new(
        args,
        synthetic_m3_map(2, 1),
        Controls::default(),
        None,
        None,
    );

    app.handle_key_input(winit::keyboard::KeyCode::F13, ElementState::Pressed, false);
    assert!(app.hud_sync.hud_state.popup.is_none());

    app.print_line("Screenshot saved: test.png");
    let saved = app.hud_sync.hud_state.popup.as_ref().expect("saved popup");
    assert_eq!(saved.title, "Screenshot Saved");

    app.print_line("Screenshot failed: disk full");
    let failed = app.hud_sync.hud_state.popup.as_ref().expect("failed popup");
    assert_eq!(failed.title, "Screenshot Failed");
    assert_eq!(failed.value.as_deref(), Some("disk full"));
}

#[test]
fn shot_info_uses_cli_sampling_name_and_ui_scale() {
    let args = Args::parse_from(["mandrake", "--game", "myth3", "--sampling", "sharp"]);
    let mut app = M3WindowApp::new(
        args,
        synthetic_m3_map(2, 1),
        Controls::default(),
        None,
        None,
    );
    app.render_host.ui = UiScale::new(UiScaleMode::Zoom(150), 1920, 1080);

    let info = app.shot_info((1920, 1080));
    assert_eq!(info.sampling, "sharp");
    assert_eq!(info.ui_scale.as_deref(), Some("150"));
}

#[test]
fn m3_frame_budget_tracks_warmup_intervals_and_submit() {
    let mut budget = M3FrameBudget::new(1.0);
    let t0 = Instant::now();
    assert!(!budget.record(t0, 1.0, None));
    budget.record_submit(0.2, 0.3);
    assert!(budget.submit_ms.is_empty());

    let t_warm = t0 + crate::app::frame_budget::WARM_UP;
    assert!(!budget.record(t_warm, 1.5, None));
    budget.record_submit(0.25, 0.35);
    assert_eq!(budget.frame_ms.len(), 1);
    assert_eq!(budget.submit_ms, vec![0.25]);
    assert_eq!(budget.present_ms, vec![0.35]);

    let t_done = t_warm + Duration::from_secs(2);
    assert!(budget.record(t_done, 2.0, None));
    assert!(budget.reported);
}

#[test]
fn key_input_uses_mapped_myth_key_over_physical_code() {
    let args = Args::parse_from(["mandrake", "--game", "myth3"]);
    let mut app = M3WindowApp::new(
        args,
        synthetic_m3_map(2, 1),
        Controls::default(),
        None,
        None,
    );
    let mapped_i = crate::app::input::myth_key(winit::keyboard::KeyCode::KeyI);
    assert!(!app.hud_sync.hud_state.inventory_open);
    app.handle_key_input_with(
        Some(winit::keyboard::KeyCode::KeyQ),
        mapped_i,
        ElementState::Pressed,
        false,
    );
    assert!(app.hud_sync.hud_state.inventory_open);
}

#[test]
fn dev_console_open_suppresses_edge_scroll_hud_cursor_and_active_drags() {
    let mut controls = Controls::default();
    controls.options.enable_mouse_movement = true;
    let args = Args::parse_from(["mandrake", "--game", "myth3"]);
    let mut app = M3WindowApp::new(args, synthetic_m3_map(2, 1), controls, None, None);
    app.render_host.size = (1280, 720);
    app.input.mouse = Some((0.0, 360.0));
    app.input.middle_drag_last = Some((100.0, 100.0));
    app.input.hud_left_down = true;
    app.hud_sync.hud_state.selection_box = Some([10.0, 10.0, 50.0, 50.0]);

    app.render_host.dev_console.open();
    app.cancel_active_mouse_input();
    app.sync_hud_cursor();

    assert!(app.input.middle_drag_last.is_none());
    assert!(!app.input.hud_left_down);
    assert!(app.hud_sync.hud_state.selection_box.is_none());
    assert!(app.hud_sync.hud_state.cursor.is_none());
    assert!(!app.hides_system_cursor());

    let cam_before = app.camera_rig.camera.current_state();
    for _ in 0..8 {
        app.step_observer();
    }
    let cam_after = app.camera_rig.camera.current_state();
    assert_eq!(cam_before.target, cam_after.target);
    assert_eq!(cam_before.yaw, cam_after.yaw);
}

#[test]
fn m3_window_app_game_tick_reports_sim_tick() {
    let args = Args::parse_from(["mandrake", "--game", "myth3"]);
    let mut app = M3WindowApp::new(
        args,
        synthetic_m3_map(2, 1),
        Controls::default(),
        None,
        None,
    );
    assert_eq!(app.game_tick(), Some(0));
    app.sim_tick = 1842;
    assert_eq!(app.game_tick(), Some(1842));
}
