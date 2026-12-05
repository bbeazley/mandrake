use std::collections::HashSet;

use mandrake_ballistic::camera::EditorCamera;
use mandrake_ballistic::map_script::{compile_map_actions, decompile_map_actions};
use mandrake_ballistic::mesh_edit::{
    AxisMode, BandGridSession, BrushSettings, BrushShape, CellPaintStroke, HeightLockMode,
    MARKER_FLAG_DETONATES_IMMEDIATELY, MARKER_FLAG_INVISIBLE, MARKER_FLAG_NETGAME_TARGET,
    MARKER_FLAG_STONE, MarkerDragSession, MarkerEditPatch, MeshEditTool, ModifyMask, NewMeshSpec,
    PALETTE_FLAG_AMBIENT_LIFE, PALETTE_FLAG_UNCONTROLLABLE, PullGridSession, SmoothGridSession,
    angle_to_degrees, brush_weight, cmd_add_palette, cmd_auto_set_media_terrain_type,
    cmd_batch_edit_markers, cmd_clear_pitch_and_roll, cmd_delete_markers, cmd_delete_palette,
    cmd_edit_palette, cmd_place_marker, cmd_raise_mesh_edges, cmd_set_physical_to_render,
    cmd_set_render_to_physical, create_new_mesh_in_project, make_palette_entry,
    media_depth_to_terrain_type, palette_extra_flags, palette_marker_counts,
    select_markers_for_palette, select_markers_for_team_group, snap_mesh_pixels,
};
use mandrake_ballistic::mesh_editor::MeshEditorSession;
use mandrake_ballistic::overlays::{
    BrushCursorOverlay, GridOverlayKind, MarkerDisplayMode, ViewportDisplayOptions,
    build_brush_cursor_lines, build_selected_cells_overlay, build_selected_markers_overlay,
};
use mandrake_ballistic::picking::{
    ClickTarget, MESH_FLAG_CELL_IS_MEDIA, MESH_FLAG_VERTEX_IS_MEDIA, cells_in_screen_rect,
    markers_in_screen_rect, pick_marker, pick_mesh_grid,
};
use mandrake_ballistic::project::PluginProject;
use mandrake_ballistic::scene::BallisticMeshScene;
use mandrake_ballistic::undo::{MeshSyncScope, MeshUndoStack};
use mandrake_ballistic::viewport::OffscreenTarget;
use mandrake_common::FourCC;
use mandrake_m3_render::m3_cell_render_height;
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{
    M3_MARKER_TYPE_LOCAL_PROJ_GROUP, M3EditableMesh, M3MeshTag, open_m3_tags_with_plugins,
};
use mandrake_tag::map_action::MeshMapActions;
use mandrake_tag::mesh::MarkerPaletteEntry;

fn headless_device_queue() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .or_else(|_| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
            ..Default::default()
        }))
    })
    .ok()?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Ballistic B5 Headless Device"),
        ..Default::default()
    }))
    .ok()
}

#[test]
fn pull_grid_falloff_clamps_modify_masks_markers_and_undo_redo() {
    let mut editable = M3EditableMesh::new_flat(1, 1).expect("flat 1x1 mesh");
    let pal = make_palette_entry(MarkerPaletteEntry::TYPE_UNIT, FourCC(*b"u001"), 0, 0, 0);
    cmd_add_palette(&mut editable, pal);
    let (m_idx, _) = cmd_place_marker(&mut editable, 0, 16.0, 16.0).expect("place marker");
    editable.set_marker_height(m_idx, 128);
    editable.mesh.markers[m_idx].z = 128;

    let original_cells = editable.mesh.cells.clone();
    let original_z = editable.mesh.markers[m_idx].z;
    let mut undo = MeshUndoStack::default();

    assert!(brush_weight(0.0, 0.0, BrushShape::Round, 4.0, 0.75) > 0.99);
    assert_eq!(brush_weight(4.1, 0.0, BrushShape::Round, 4.0, 0.75), 0.0);
    assert!(brush_weight(3.5, 3.5, BrushShape::Square, 4.0, 0.5) > 0.0);
    assert_eq!(brush_weight(3.5, 3.5, BrushShape::Round, 4.0, 0.5), 0.0);

    let settings = BrushSettings {
        shape: BrushShape::Round,
        radius: 5.0,
        softness: 0.75,
        clamp_min_enabled: false,
        clamp_max_enabled: true,
        clamp_max: 2.0,
        modify: ModifyMask {
            render: true,
            physics: true,
            media: false,
            markers_with_mesh: true,
        },
        ..Default::default()
    };

    let session = PullGridSession::begin(&editable, 16.0, 16.0, settings).expect("pull session");
    session.apply_delta(&mut editable, 4.0);
    let cmd = session.finish(&editable);
    undo.push(cmd);

    let center_cell = editable.mesh.cells[16 * 32 + 16];
    let edge_cell = editable.mesh.cells[16 * 32 + 20];
    assert_eq!(
        center_cell.physical_height, 1024,
        "plateau clamp at 2.0 world units must cap physical height at 1024"
    );
    assert_eq!(m3_cell_render_height(&center_cell), 1024);
    assert!(
        edge_cell.physical_height > 0 && edge_cell.physical_height < center_cell.physical_height
    );
    assert_eq!(
        editable.mesh.markers[m_idx].z,
        1024 + 128,
        "marker must rise with mesh preserving its elevation above terrain"
    );

    let (_, scope) = undo.undo(&mut editable).expect("undo pull");
    assert!(scope.terrain && scope.markers);
    assert_eq!(editable.mesh.cells, original_cells);
    assert_eq!(editable.mesh.markers[m_idx].z, original_z);

    let (_, redo_scope) = undo.redo(&mut editable).expect("redo pull");
    assert!(redo_scope.terrain && redo_scope.markers);
    assert_eq!(editable.mesh.cells[16 * 32 + 16].physical_height, 1024);
    assert_eq!(editable.mesh.markers[m_idx].z, 1024 + 128);
}

#[test]
fn smooth_unsmooth_and_band_grid_behave_and_roundtrip_undo() {
    let mut editable = M3EditableMesh::new_flat(1, 1).expect("flat 1x1 mesh");
    let peak_idx = 16 * 32 + 16;
    editable.mesh.cells[peak_idx].physical_height = 2048;

    let mut undo = MeshUndoStack::default();
    let settings = BrushSettings {
        shape: BrushShape::Round,
        radius: 3.0,
        softness: 0.5,
        ..Default::default()
    };

    let smooth = SmoothGridSession::begin(&editable, 16.0, 16.0, settings).expect("smooth session");
    smooth.apply_delta(&mut editable, 2.0);
    let smoothed_peak = editable.mesh.cells[peak_idx].physical_height;
    assert!(
        smoothed_peak < 2048,
        "dragging up with Smooth must lower isolated peak toward neighbor mean"
    );
    undo.push(smooth.finish(&editable));

    undo.undo(&mut editable).expect("undo smooth");
    assert_eq!(editable.mesh.cells[peak_idx].physical_height, 2048);

    let unsmooth =
        SmoothGridSession::begin(&editable, 16.0, 16.0, settings).expect("unsmooth session");
    unsmooth.apply_delta(&mut editable, -2.0);
    assert!(
        editable.mesh.cells[peak_idx].physical_height > 2048,
        "dragging down with Smooth must sharpen/unsmooth isolated peak upward"
    );
    undo.push(unsmooth.finish(&editable));

    let selected: HashSet<usize> = [10 * 32 + 10, 10 * 32 + 11, 11 * 32 + 10]
        .into_iter()
        .collect();
    let band = BandGridSession::begin(&editable, &selected, settings).expect("band session");
    band.apply_delta(&mut editable, 1.5);
    undo.push(band.finish(&editable));
    for &idx in &selected {
        assert_eq!(editable.mesh.cells[idx].physical_height, 768);
        assert_eq!(m3_cell_render_height(&editable.mesh.cells[idx]), 768);
    }

    undo.undo(&mut editable).expect("undo band grid");
    for &idx in &selected {
        assert_eq!(editable.mesh.cells[idx].physical_height, 0);
    }
}

#[test]
fn terrain_type_water_media_and_f1_f2_f3_f5_clear_pitch_roll() {
    let mut editable = M3EditableMesh::new_flat(1, 1).expect("flat 1x1 mesh");
    let mut undo = MeshUndoStack::default();

    let mut tp = CellPaintStroke::new("Paint Terrain Type", false);
    assert!(tp.paint_terrain_type(
        &mut editable,
        5.2,
        5.8,
        (5, 5),
        true,
        BrushShape::Round,
        0.5,
        14,
    ));
    let (hi, lo) = editable.mesh.cells[5 * 32 + 5].terrain_types();
    assert_eq!((hi, lo), (6, 14), "small brush paints only hit triangle");

    assert!(tp.paint_terrain_type(
        &mut editable,
        10.5,
        10.5,
        (10, 10),
        false,
        BrushShape::Square,
        1.5,
        10,
    ));
    assert_eq!(editable.mesh.cells[10 * 32 + 10].terrain_types(), (10, 10));
    undo.push(tp.finish(&editable));

    let mut wp = CellPaintStroke::new("Paint Media", true);
    assert!(wp.paint_water(
        &mut editable,
        16.5,
        16.5,
        BrushShape::Square,
        2.0,
        512,
        true,
    ));
    let wet_idx = 16 * 32 + 16;
    assert_ne!(
        editable.mesh.cells[wet_idx].flags & MESH_FLAG_CELL_IS_MEDIA,
        0
    );
    assert_ne!(
        editable.mesh.cells[wet_idx].flags & MESH_FLAG_VERTEX_IS_MEDIA,
        0
    );
    assert_eq!(editable.mesh.cells[wet_idx].media_height, 512);
    undo.push(wp.finish(&editable));

    assert_eq!(media_depth_to_terrain_type(0), None);
    assert_eq!(media_depth_to_terrain_type(64), Some(0));
    assert_eq!(media_depth_to_terrain_type(180), Some(1));
    assert_eq!(media_depth_to_terrain_type(300), Some(2));
    assert_eq!(media_depth_to_terrain_type(512), Some(3));

    for (col_offset, depth) in [(0usize, 64i16), (1, 180), (2, 300), (3, 500)] {
        let c = 14 + col_offset;
        for dr in 0..=1 {
            for dc in 0..=1 {
                let idx = (20 + dr) * 32 + (c + dc);
                editable.mesh.cells[idx].media_height = 512;
                editable.mesh.cells[idx].physical_height = 512 - depth;
                editable.mesh.cells[idx].flags |= MESH_FLAG_VERTEX_IS_MEDIA;
            }
        }
        editable.mesh.cells[20 * 32 + c].flags |= MESH_FLAG_CELL_IS_MEDIA;
    }
    let f3_cells: HashSet<usize> = [20 * 32 + 14, 20 * 32 + 17].into_iter().collect();
    let f3_cmd = cmd_auto_set_media_terrain_type(&mut editable, &f3_cells);
    undo.push(f3_cmd);
    assert_eq!(editable.mesh.cells[20 * 32 + 17].terrain_types(), (3, 3));

    let mut wp_clear = CellPaintStroke::new("Clear Media", true);
    assert!(wp_clear.paint_water(
        &mut editable,
        16.5,
        16.5,
        BrushShape::Square,
        3.0,
        512,
        false,
    ));
    assert_eq!(
        editable.mesh.cells[wet_idx].flags & MESH_FLAG_CELL_IS_MEDIA,
        0
    );
    assert_eq!(
        editable.mesh.cells[wet_idx].flags & MESH_FLAG_VERTEX_IS_MEDIA,
        0
    );
    undo.push(wp_clear.finish(&editable));

    editable.mesh.cells[0].physical_height = 256;
    editable.mesh.cells[0].model_index = 511;
    let only_zero: HashSet<usize> = [0].into_iter().collect();
    let f2 = cmd_set_physical_to_render(&mut editable, &only_zero, true);
    undo.push(f2);
    assert_eq!(editable.mesh.cells[0].physical_height, 768);
    assert_eq!(editable.mesh.cells[0].model_index, -1);

    editable.mesh.cells[0].model_index = 255;
    let f1 = cmd_set_render_to_physical(&mut editable, &only_zero);
    undo.push(f1);
    assert_eq!(editable.mesh.cells[0].physical_height, 768);
    assert_eq!(editable.mesh.cells[0].model_index, -1);

    let f5 = cmd_raise_mesh_edges(&mut editable, true);
    undo.push(f5);
    assert!(editable.mesh.cells[0].physical_height > 768);
    assert_eq!(editable.mesh.cells[16 * 32 + 16].physical_height, 0);

    let pal = make_palette_entry(MarkerPaletteEntry::TYPE_SCENERY, FourCC(*b"tree"), 0, 0, 0);
    cmd_add_palette(&mut editable, pal);
    let (mi, _) = cmd_place_marker(&mut editable, 0, 12.0, 12.0).expect("place marker");
    editable.set_marker_orientation(mi, 4096, 1234, -567);
    editable.mesh.markers[mi].roll = -567;
    let cpr = cmd_clear_pitch_and_roll(&mut editable, &HashSet::new());
    undo.push(cpr);
    assert_eq!(editable.mesh.markers[mi].yaw, 4096);
    assert_eq!(editable.mesh.markers[mi].pitch, 0);
    assert_eq!(editable.marker_roll(mi), Some(0));

    let (_, _) = undo.undo(&mut editable).expect("undo clear pitch/roll");
    assert_eq!(editable.mesh.markers[mi].pitch, 1234);
    assert_eq!(editable.marker_roll(mi), Some(-567));
}

#[test]
fn picking_distinguishes_render_physics_media_and_markers() {
    let mut editable = M3EditableMesh::new_flat(1, 1).expect("flat 1x1 mesh");
    for cell in &mut editable.mesh.cells {
        cell.physical_height = 0;
        cell.model_index = 1023;
        cell.media_height = 2048;
        cell.flags |= MESH_FLAG_VERTEX_IS_MEDIA | MESH_FLAG_CELL_IS_MEDIA;
    }

    let cam = EditorCamera::for_mesh(&editable.mesh);
    let vp = [800.0, 600.0];
    let center = [400.0, 300.0];

    let hit_phys = pick_mesh_grid(&editable.mesh, &cam, center, vp, ClickTarget::Physics, 0)
        .expect("physics hit");
    let hit_render = pick_mesh_grid(&editable.mesh, &cam, center, vp, ClickTarget::Render, 0)
        .expect("render hit");
    let hit_media =
        pick_mesh_grid(&editable.mesh, &cam, center, vp, ClickTarget::Media, 0).expect("media hit");
    let hit_none = pick_mesh_grid(&editable.mesh, &cam, center, vp, ClickTarget::None, 0);

    assert!(hit_none.is_none());
    assert!((hit_phys.world_pos[1] - 0.0).abs() < 1e-3);
    assert!((hit_render.world_pos[1] - 2.0).abs() < 1e-3);
    assert!((hit_media.world_pos[1] - 4.0).abs() < 1e-3);

    let cells = cells_in_screen_rect(
        &editable.mesh,
        &cam,
        [300.0, 200.0],
        [500.0, 400.0],
        vp,
        ClickTarget::Physics,
        0,
    );
    assert!(!cells.is_empty());

    let marker_input = mandrake_ballistic::overlays::MarkerOverlayInput {
        marker_type: MarkerPaletteEntry::TYPE_UNIT,
        difficulty_flags: 0,
        invisible: false,
        world_pos: [0.0, 0.0, 0.0],
        model_matrix: mandrake_view::m3::m3_model_matrix([0.0, 0.0, 0.0], 0, 1.0),
        local_bounds: None,
        has_model: false,
    };
    let picked = pick_marker(&[marker_input], &cam, center, vp);
    assert_eq!(picked, Some(0));
    let boxed = markers_in_screen_rect(&[marker_input], &cam, [200.0, 150.0], [600.0, 450.0], vp);
    assert_eq!(boxed, vec![0]);
}

#[test]
fn marker_selection_transform_batch_edit_and_palette_crud_reindexing() {
    let mut editable = M3EditableMesh::new_flat(1, 1).expect("flat 1x1 mesh");
    let mut undo = MeshUndoStack::default();

    let p0 = make_palette_entry(
        MarkerPaletteEntry::TYPE_UNIT,
        FourCC(*b"war1"),
        -1,
        PALETTE_FLAG_UNCONTROLLABLE | PALETTE_FLAG_AMBIENT_LIFE,
        0b1011,
    );
    let p1 = make_palette_entry(MarkerPaletteEntry::TYPE_UNIT, FourCC(*b"arc1"), 0, 0, 0);
    let p2 = make_palette_entry(MarkerPaletteEntry::TYPE_UNIT, FourCC(*b"dwr1"), -1, 0, 0);
    let p3 = make_palette_entry(M3_MARKER_TYPE_LOCAL_PROJ_GROUP, FourCC(*b"lpg1"), 0, 0, 0);

    let (i0, c0) = cmd_add_palette(&mut editable, p0);
    undo.push(c0);
    let (i1, c1) = cmd_add_palette(&mut editable, p1);
    undo.push(c1);
    let (i2, c2) = cmd_add_palette(&mut editable, p2);
    undo.push(c2);
    let (i3, c3) = cmd_add_palette(&mut editable, p3);
    undo.push(c3);

    assert_eq!(editable.mesh.palettes[i0].team_index(), -1);
    assert_eq!(palette_extra_flags(&editable.mesh.palettes[i0]), 0b1011);

    let (m0, cm0) = cmd_place_marker(&mut editable, i0, 10.0, 10.0).expect("m0");
    undo.push(cm0);
    let (m1, cm1) = cmd_place_marker(&mut editable, i1, 12.0, 10.0).expect("m1");
    undo.push(cm1);
    let (m2, cm2) = cmd_place_marker(&mut editable, i2, 14.0, 10.0).expect("m2");
    undo.push(cm2);
    let (m3, cm3) = cmd_place_marker(&mut editable, i3, 16.0, 10.0).expect("m3");
    undo.push(cm3);

    let team_neg1 = select_markers_for_team_group(&editable, m0);
    assert_eq!(team_neg1, HashSet::from([m0, m2]));
    assert_eq!(
        select_markers_for_palette(&editable, i1),
        HashSet::from([m1])
    );

    let drag = MarkerDragSession::begin(&editable, &HashSet::from([m0, m1])).expect("drag");
    drag.apply_translate_xz(&mut editable, 2.0, -1.0);
    drag.apply_rotate_yaw(&mut editable, 90.0);
    undo.push(drag.finish(&editable, "Move & Rotate"));
    assert_eq!(editable.mesh.markers[m0].x, (12.0 * 512.0) as i32);
    assert!((angle_to_degrees(editable.mesh.markers[m0].yaw) - 90.0).abs() < 0.2);

    let patch = MarkerEditPatch {
        yaw_deg: Some(180.0),
        difficulty: Some(4),
        flag_invisible: Some(true),
        flag_stone: Some(true),
        flag_detonates_immediately: Some(true),
        flag_netgame_target: Some(true),
        ..Default::default()
    };
    let batch = cmd_batch_edit_markers(&mut editable, &HashSet::from([m0, m2]), &patch);
    undo.push(batch);

    for idx in [m0, m2] {
        let m = &editable.mesh.markers[idx];
        assert_eq!(m.difficulty_flags, 4);
        assert_ne!(m.flags & MARKER_FLAG_INVISIBLE, 0);
        assert_ne!(m.flags & MARKER_FLAG_STONE, 0);
        assert_ne!(m.flags & MARKER_FLAG_DETONATES_IMMEDIATELY, 0);
        assert_ne!(m.flags & MARKER_FLAG_NETGAME_TARGET, 0);
        assert!((angle_to_degrees(m.yaw) - 180.0).abs() < 0.2);
    }
    assert_eq!(editable.mesh.markers[m1].difficulty_flags, 0);

    let counts = palette_marker_counts(&editable);
    assert_eq!(counts[i0], (0, 1));
    assert_eq!(counts[i1], (1, 0));
    assert_eq!(counts[i2], (0, 1));
    assert_eq!(counts[i3], (1, 0));

    let edited_pal = make_palette_entry(MarkerPaletteEntry::TYPE_UNIT, FourCC(*b"arc2"), 2, 0, 0);
    undo.push(cmd_edit_palette(&mut editable, i1, edited_pal).expect("edit pal"));
    assert_eq!(editable.mesh.palettes[i1].tag_id, FourCC(*b"arc2"));

    undo.push(cmd_delete_palette(&mut editable, i0).expect("delete pal 0"));
    assert_eq!(editable.mesh.palettes.len(), 3);
    assert_eq!(editable.mesh.markers.len(), 3);
    assert_eq!(editable.mesh.markers[0].palette_index, 0);
    assert_eq!(editable.mesh.markers[1].palette_index, 1);
    assert_eq!(editable.mesh.markers[2].palette_index, 0);

    let del_m = cmd_delete_markers(&mut editable, &HashSet::from([0]));
    undo.push(del_m);
    assert_eq!(editable.mesh.markers.len(), 2);

    undo.undo(&mut editable).expect("undo delete marker");
    undo.undo(&mut editable).expect("undo delete palette");
    assert_eq!(editable.mesh.palettes.len(), 4);
    assert_eq!(editable.mesh.markers.len(), 4);
    assert_eq!(
        editable.mesh.markers[m3].marker_type,
        M3_MARKER_TYPE_LOCAL_PROJ_GROUP
    );
    let _ = HeightLockMode::LockZ;
}

#[test]
fn new_mesh_snapping_and_end_to_end_sculpt_script_save_reopen() {
    assert_eq!(snap_mesh_pixels(100), (1, 252));
    assert_eq!(snap_mesh_pixels(252), (1, 252));
    assert_eq!(snap_mesh_pixels(300), (1, 252));
    assert_eq!(snap_mesh_pixels(450), (2, 504));
    assert_eq!(snap_mesh_pixels(4032), (16, 4032));
    assert_eq!(snap_mesh_pixels(9999), (16, 4032));

    let mut project = PluginProject::new_empty();
    project.name = "B5 End-to-End Map".to_owned();
    let bundle = create_new_mesh_in_project(
        &mut project,
        &NewMeshSpec {
            mesh_id: FourCC(*b"b5m1"),
            name: "Highland Basin".to_owned(),
            pixel_width: 500,
            pixel_height: 260,
        },
    )
    .expect("create new mesh bundle");

    assert_eq!((bundle.submesh_w, bundle.submesh_h), (2, 1));
    assert!(project.contains(bundle.mesh_key));
    assert!(project.contains(bundle.txst_key));
    assert!(project.contains(bundle.glli_key));
    assert!(project.contains(bundle.stli_key));
    assert_eq!(project.entry_tags.len(), 1);
    assert_eq!(project.entry_tags[0].tag_id, FourCC(*b"b5m1"));

    let initial_bytes = project
        .get_tag(bundle.mesh_key)
        .expect("mesh tag")
        .data
        .clone();
    let mut session = MeshEditorSession::from_bytes(&initial_bytes).expect("open session");

    let pull = PullGridSession::begin(&session.editable, 32.0, 16.0, BrushSettings::default())
        .expect("pull");
    pull.apply_delta(&mut session.editable, 3.0);
    session.undo.push(pull.finish(&session.editable));

    let (pal_idx, pal_cmd) = cmd_add_palette(
        &mut session.editable,
        make_palette_entry(MarkerPaletteEntry::TYPE_UNIT, FourCC(*b"u001"), 0, 0, 0),
    );
    session.undo.push(pal_cmd);
    let (_, m_cmd) = cmd_place_marker(&mut session.editable, pal_idx, 32.0, 16.0).expect("marker");
    session.undo.push(m_cmd);

    session.script_text = r#"
action 1 'ctrl' {
    deactivates: on_trigger
    flags: initially_active
    delay: 30
    string 'name' = "Intro\0"
    monster 'subj' = [10000]
}
"#
    .to_owned();
    let script_scope = session
        .apply_script_to_mesh()
        .expect("compile & apply script");
    assert_eq!(script_scope, MeshSyncScope::MAP_ACTIONS);

    let updated_bytes = session.editable.to_bytes().expect("serialize edited mesh");
    assert!(project.replace_tag_data(bundle.mesh_key, updated_bytes));

    let tmp_root =
        std::env::temp_dir().join(format!("mandrake-ballistic-b5-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_root);
    std::fs::create_dir_all(tmp_root.join("tags")).expect("mkdir tags");
    std::fs::create_dir_all(tmp_root.join("plugins")).expect("mkdir plugins");

    let base_empty = mandrake_tag::m3::build_m3_plugin("small", "", &[], &[]).expect("base tag");
    std::fs::write(tmp_root.join("tags").join("small.tag"), base_empty).expect("write small.tag");

    let plugin_path = tmp_root.join("plugins").join("b5_test.tag");
    project.save_as(&plugin_path).expect("save plugin");

    let reopened = open_m3_tags_with_plugins(&tmp_root, &["b5_test"], false)
        .expect("reopen via open_m3_tags_with_plugins");
    let mesh_entry = reopened
        .find_tag_by_id(FourCC(*b"mesh"), FourCC(*b"b5m1"))
        .expect("reopened mesh entry");
    let raw = reopened
        .get_tag_data(mesh_entry)
        .expect("reopened mesh bytes");
    let parsed = M3MeshTag::from_bytes(&raw).expect("parse reopened mesh");
    assert_eq!((parsed.mesh.submesh_w, parsed.mesh.submesh_h), (2, 1));
    assert_eq!(parsed.header.terrain_txst, Some(bundle.txst_key.id));
    assert_eq!(parsed.header.global_lighting_tag, Some(bundle.glli_key.id));
    assert_eq!(parsed.header.string_list_tag, Some(bundle.stli_key.id));
    assert!(parsed.mesh.cells[16 * 64 + 32].physical_height > 1000);
    assert_eq!(parsed.mesh.markers.len(), 1);
    assert_eq!(parsed.mesh.palettes.len(), 1);

    let actions = MeshMapActions::from_mesh_bytes(&raw).expect("parse reopened map actions");
    assert_eq!(actions.actions.len(), 1);
    assert_eq!(actions.actions[0].identifier, 1);
    let roundtrip_text = decompile_map_actions(&actions);
    assert_eq!(compile_map_actions(&roundtrip_text).expect("rt"), actions);

    let _ = std::fs::remove_dir_all(&tmp_root);
}

#[test]
fn offscreen_render_sculpted_mesh_with_brush_cursor_and_selections() {
    let Some((device, queue)) = headless_device_queue() else {
        return;
    };

    let mut project = PluginProject::new_empty();
    let bundle = create_new_mesh_in_project(
        &mut project,
        &NewMeshSpec {
            mesh_id: FourCC(*b"vis1"),
            name: "Visual Sculpt Test".to_owned(),
            pixel_width: 252,
            pixel_height: 252,
        },
    )
    .expect("create visual test mesh");

    let initial_bytes = project.get_tag(bundle.mesh_key).expect("mesh").data.clone();
    let mut editable = M3EditableMesh::from_bytes(&initial_bytes).expect("editable");

    let pull = PullGridSession::begin(
        &editable,
        16.0,
        16.0,
        BrushSettings {
            radius: 7.0,
            softness: 0.75,
            ..Default::default()
        },
    )
    .expect("pull");
    pull.apply_delta(&mut editable, 3.5);

    let mut tp = CellPaintStroke::new("Terrain", false);
    tp.paint_terrain_type(
        &mut editable,
        20.0,
        14.0,
        (20, 14),
        false,
        BrushShape::Round,
        3.5,
        10,
    );

    let (pal_idx, _) = cmd_add_palette(
        &mut editable,
        make_palette_entry(MarkerPaletteEntry::TYPE_UNIT, FourCC(*b"u001"), 0, 0, 0),
    );
    let (m0, _) = cmd_place_marker(&mut editable, pal_idx, 14.0, 15.0).expect("m0");
    let (m1, _) = cmd_place_marker(&mut editable, pal_idx, 18.0, 17.0).expect("m1");

    let edited_bytes = editable.to_bytes().expect("serialize");
    project.replace_tag_data(bundle.mesh_key, edited_bytes.clone());
    let archive = TagArchive::from_bytes(project.serialize_bytes().expect("plugin")).expect("arch");
    let parsed = M3MeshTag::from_bytes(&edited_bytes).expect("parsed");

    let mut scene =
        BallisticMeshScene::build(&device, &queue, &archive, parsed, bundle.mesh_key.id, None);
    scene.sync_terrain_and_water(&device, &queue, &editable, true);

    let brush = BrushCursorOverlay {
        center_col: 16.0,
        center_row: 16.0,
        radius: 5.0,
        softness: 0.65,
        shape: BrushShape::Round,
        grid_kind: GridOverlayKind::Render,
        default_media_height: 0,
        color: [0.24, 0.94, 0.45, 1.0],
    };
    let selected_cells: HashSet<usize> = (11..=13)
        .flat_map(|r| (11..=13).map(move |c| r * 32 + c))
        .collect();
    let selected_markers: HashSet<usize> = [m0, m1].into_iter().collect();

    assert!(!build_brush_cursor_lines(&editable.mesh, &brush).is_empty());
    let (sel_tris, sel_lines) =
        build_selected_cells_overlay(&editable.mesh, &selected_cells, GridOverlayKind::Render);
    assert!(!sel_tris.is_empty() && !sel_lines.is_empty());
    assert!(
        !build_selected_markers_overlay(
            &scene.placed_marker_overlays(),
            &selected_markers,
            AxisMode::Local
        )
        .is_empty()
    );

    scene.update_editor_overlays(
        &device,
        &queue,
        Some(&brush),
        &selected_cells,
        &selected_markers,
        GridOverlayKind::Render,
        AxisMode::Local,
    );

    let mut camera = EditorCamera::for_mesh(&scene.mesh().mesh);
    camera.distance = 22.0;
    camera.pitch = 0.72;
    camera.yaw = 0.45;
    let options = ViewportDisplayOptions {
        show_colormap: true,
        show_terrain_type: true,
        show_render_grid: true,
        show_physics_grid: false,
        show_media_grid: false,
        show_water: true,
        animate_water: false,
        show_ground_sprites: false,
        marker_mode: MarkerDisplayMode::BoundingBoxes,
    };

    let size = (640u32, 480u32);
    let target = OffscreenTarget::new(&device, size.0, size.1);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("B5 Visual Verification Encoder"),
    });
    scene.render_frame(
        &device,
        &queue,
        &mut encoder,
        &target.color_srgb,
        &target.color_unorm,
        &target.depth,
        size,
        &camera,
        &options,
        0.5,
    );
    queue.submit(Some(encoder.finish()));
    let rgba = target.readback_rgba(&device, &queue).expect("readback");
    assert_eq!(rgba.len(), (size.0 * size.1 * 4) as usize);

    if let Ok(path) = std::env::var("BALLISTIC_B5_DUMP_PNG")
        && let Some(img) = image::RgbaImage::from_raw(size.0, size.1, rgba.clone())
    {
        if let Some(parent) = std::path::Path::new(&path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        img.save(&path).expect("save B5 visual verification png");
    }

    let mut unique = HashSet::new();
    for px in rgba.as_chunks::<4>().0 {
        unique.insert((px[0], px[1], px[2]));
    }
    assert!(
        unique.len() > 20,
        "sculpted mesh with overlays must render varied shaded+overlay pixels, got {}",
        unique.len()
    );

    assert_eq!(
        MeshEditTool::PullGrid.cycle_next(),
        MeshEditTool::SmoothGrid
    );
}
