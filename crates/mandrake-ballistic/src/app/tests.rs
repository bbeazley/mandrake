use std::time::Duration;

use mandrake_tag::m3::M3EditableMesh;

use super::*;
use crate::viewport::{MAX_GPU_RENDER_INTERVAL, headless_render_state};

fn run_virtual_frame(
    ctx: &egui::Context,
    app: &mut BallisticApp,
    time_sec: f64,
) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1360.0, 860.0))),
        time: Some(time_sec),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        app.render_root_ui(ui);
    });
    out.textures_delta.clear();
    out
}

fn build_synthetic_mesh_bytes() -> Vec<u8> {
    let mut editable = M3EditableMesh::new_flat(1, 1).expect("flat 1x1 mesh");
    for r in 0..32usize {
        for c in 0..32usize {
            let idx = r * 32 + c;
            if (8..24).contains(&r) && (8..24).contains(&c) {
                editable.mesh.cells[idx].physical_height = -256;
                editable.mesh.cells[idx].media_height = 128;
                editable.mesh.cells[idx].flags = 0x1800 | (1 << 4) | 1;
            }
        }
    }
    editable.to_bytes().expect("serialize synthetic mesh")
}

#[test]
fn mesh_viewport_layout_idle_zero_repaint_and_60fps_cap() {
    let ctx = egui::Context::default();
    BallisticApp::configure_style(&ctx);

    let wgpu_state = headless_render_state().ok();
    let mut app = BallisticApp::new_with_wgpu(None, None, wgpu_state);
    let mesh_key = app
        .project_mut()
        .create_tag(FourCC(*b"mesh"), FourCC(*b"wtr1"), "Synthetic Map")
        .expect("create synthetic mesh tag");
    let mesh_bytes = build_synthetic_mesh_bytes();
    assert!(app.project_mut().replace_tag_data(mesh_key, mesh_bytes));
    app.open_tab(&ctx, mesh_key);

    let mut t = 0.0;
    let _ = run_virtual_frame(&ctx, &mut app, t);
    t += 0.5;
    std::thread::sleep(Duration::from_millis(20));
    let _ = run_virtual_frame(&ctx, &mut app, t);

    let rect = app
        .viewport()
        .last_canvas_rect()
        .expect("3D viewport canvas rect must be allocated");
    assert!(
        rect.min.x >= 0.0 && rect.max.x <= 1360.0 && rect.min.y >= 0.0 && rect.max.y <= 860.0,
        "viewport rect {rect:?} must lie strictly within 1360x860 window"
    );
    assert!(
        rect.width() >= 400.0 && rect.height() >= 400.0,
        "viewport rect {rect:?} must have generous size (>= 400x400)"
    );

    if let Some(session) = app.mesh_session_mut(mesh_key) {
        session.show_palette_sidebar = true;
    }
    t += 0.5;
    std::thread::sleep(Duration::from_millis(20));
    let _ = run_virtual_frame(&ctx, &mut app, t);
    let rect_with_palette = app
        .viewport()
        .last_canvas_rect()
        .expect("viewport rect with palette open");
    assert!(
        rect_with_palette.min.x >= 0.0
            && rect_with_palette.max.x <= 1360.0
            && rect_with_palette.min.y >= 0.0
            && rect_with_palette.max.y <= 860.0,
        "viewport rect with palette {rect_with_palette:?} must stay inside 1360x860 window"
    );
    assert!(
        rect_with_palette.width() >= 350.0 && rect_with_palette.height() >= 400.0,
        "viewport rect with palette {rect_with_palette:?} must remain usable"
    );

    if let Some(session) = app.mesh_session_mut(mesh_key) {
        session.show_palette_sidebar = false;
    }
    for _ in 0..2 {
        t += 0.5;
        std::thread::sleep(Duration::from_millis(20));
        let _ = run_virtual_frame(&ctx, &mut app, t);
    }

    if app.viewport().has_gpu() {
        let renders_before = app.viewport().render_count();
        let overlays_before = app.viewport().overlay_upload_count();
        assert!(renders_before >= 1);
        assert!(overlays_before >= 1);

        t += 0.5;
        let idle_out = run_virtual_frame(&ctx, &mut app, t);
        assert_eq!(
            app.viewport().render_count(),
            renders_before,
            "idle frame must not trigger 3D GPU rendering"
        );
        assert_eq!(
            app.viewport().overlay_upload_count(),
            overlays_before,
            "idle frame must not rebuild/upload editor overlays"
        );
        let idle_delay = idle_out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .expect("root viewport output")
            .repaint_delay;
        assert_eq!(
            idle_delay,
            Duration::MAX,
            "idle frame must not request repaints"
        );

        t += 0.5;
        std::thread::sleep(Duration::from_millis(20));
        app.viewport_mut().camera.yaw += 0.1;
        let _ = run_virtual_frame(&ctx, &mut app, t);
        assert_eq!(
            app.viewport().render_count(),
            renders_before + 1,
            "dirty camera after interval should render once"
        );

        t += 0.002;
        app.viewport_mut().camera.yaw += 0.1;
        let throttled_out = run_virtual_frame(&ctx, &mut app, t);
        assert_eq!(
            app.viewport().render_count(),
            renders_before + 1,
            "back-to-back dirty frame within 16.67 ms must be throttled to <= 60 FPS"
        );
        let throttled_delay = throttled_out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .expect("root viewport output")
            .repaint_delay;
        assert!(
            throttled_delay > Duration::ZERO && throttled_delay <= MAX_GPU_RENDER_INTERVAL,
            "throttled frame must schedule repaint within 16.67 ms, got {throttled_delay:?}"
        );

        t += 0.025;
        std::thread::sleep(Duration::from_millis(20));
        let _ = run_virtual_frame(&ctx, &mut app, t);
        assert_eq!(
            app.viewport().render_count(),
            renders_before + 2,
            "deferred dirty frame should render after 60 FPS interval elapses"
        );

        t += 0.5;
        let settled_out = run_virtual_frame(&ctx, &mut app, t);
        assert_eq!(app.viewport().render_count(), renders_before + 2);
        assert_eq!(
            settled_out
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .expect("root viewport output")
                .repaint_delay,
            Duration::MAX
        );
    }
}

#[test]
fn light_and_dark_themes_render_welcome_and_mesh_editor_cleanly() {
    let ctx = egui::Context::default();
    BallisticApp::configure_style(&ctx);

    let mut app =
        BallisticApp::new_with_options(None, None, None, Some(BallisticTheme::Light), None);
    app.apply_active_theme(&ctx);
    assert_eq!(app.active_theme(), BallisticTheme::Light);

    let _ = run_virtual_frame(&ctx, &mut app, 0.0);
    assert!(!ctx.global_style().visuals.dark_mode);

    let mesh_key = app
        .project_mut()
        .create_tag(FourCC(*b"mesh"), FourCC(*b"thm1"), "Theme Test Mesh")
        .expect("create theme test mesh");
    let mesh_bytes = build_synthetic_mesh_bytes();
    assert!(app.project_mut().replace_tag_data(mesh_key, mesh_bytes));
    app.open_tab(&ctx, mesh_key);
    app.viewport_mut().options.show_terrain_type = true;

    let _ = run_virtual_frame(&ctx, &mut app, 0.5);
    if let Some(session) = app.mesh_session_mut(mesh_key) {
        session.show_palette_sidebar = true;
        session.bottom_drawer = MeshBottomDrawer::MapActions;
    }
    let _ = run_virtual_frame(&ctx, &mut app, 1.0);

    app.select_theme(&ctx, BallisticTheme::Dark);
    assert_eq!(app.active_theme(), BallisticTheme::Dark);
    let _ = run_virtual_frame(&ctx, &mut app, 1.5);
    assert!(ctx.global_style().visuals.dark_mode);
}

#[test]
fn drawer_toggling_popout_dock_and_visual_editor_render_all_modes() {
    use crate::map_actions_ui::{MapActionsTab, default_parameter};

    let ctx = egui::Context::default();
    BallisticApp::configure_style(&ctx);

    let mut app =
        BallisticApp::new_with_options(None, None, None, Some(BallisticTheme::Light), None);
    app.apply_active_theme(&ctx);

    let mesh_key = app
        .project_mut()
        .create_tag(FourCC(*b"mesh"), FourCC(*b"act1"), "Map Actions Test Mesh")
        .expect("create map actions test mesh");
    let mesh_bytes = build_synthetic_mesh_bytes();
    assert!(app.project_mut().replace_tag_data(mesh_key, mesh_bytes));
    app.open_tab(&ctx, mesh_key);
    let _ = run_virtual_frame(&ctx, &mut app, 0.0);

    {
        let session = app.mesh_session_mut(mesh_key).expect("mesh session");
        let mut acts = Vec::new();
        session.map_actions_add_new(&mut acts);
        for kind in 0..=22i16 {
            session.editable.map_actions.actions[0]
                .parameters
                .push(default_parameter(
                    kind,
                    FourCC([
                        b'k',
                        b'0',
                        b'0' + (kind / 10) as u8,
                        b'0' + (kind % 10) as u8,
                    ]),
                ));
        }

        session.bottom_drawer = MeshBottomDrawer::Details;
        assert!(!session.is_map_actions_open());

        session.open_map_actions_docked();
        assert_eq!(session.bottom_drawer, MeshBottomDrawer::MapActions);
        assert!(session.is_map_actions_open());
        assert!(!session.map_actions_ui.popped_out);
    }
    let _ = run_virtual_frame(&ctx, &mut app, 0.5);

    {
        let session = app.mesh_session_mut(mesh_key).expect("mesh session");
        session.open_map_actions_popout();
        assert!(session.map_actions_ui.popped_out);
        assert!(session.is_map_actions_open());
        assert_eq!(session.bottom_drawer, MeshBottomDrawer::None);
    }
    let _ = run_virtual_frame(&ctx, &mut app, 1.0);

    app.select_theme(&ctx, BallisticTheme::Dark);
    {
        let session = app.mesh_session_mut(mesh_key).expect("mesh session");
        session.map_actions_ui.tab = MapActionsTab::ScriptText;
    }
    let _ = run_virtual_frame(&ctx, &mut app, 1.5);

    {
        let session = app.mesh_session_mut(mesh_key).expect("mesh session");
        session.open_map_actions_docked();
        assert!(!session.map_actions_ui.popped_out);
        assert_eq!(session.bottom_drawer, MeshBottomDrawer::MapActions);
        session.close_map_actions();
        assert!(!session.is_map_actions_open());
        assert_eq!(session.bottom_drawer, MeshBottomDrawer::None);
    }
    let _ = run_virtual_frame(&ctx, &mut app, 2.0);
}
