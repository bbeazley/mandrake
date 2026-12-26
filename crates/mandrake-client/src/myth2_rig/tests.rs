use super::landscape::{DEFERRED_TILE_SIZE, TEXTURE_COPY_OFFSET_ALIGNMENT};
use super::streaming::should_rebuild_static_scenery;
use super::*;
use mandrake_view::camera::Camera;

fn make_rgba(rect: PixelRect, seed: u8) -> Vec<u8> {
    let len = rect.width as usize * rect.height as usize * 4;
    (0..len)
        .map(|i| seed.wrapping_add((i % 251) as u8))
        .collect()
}

#[test]
fn landscape_upload_aligns_offsets_to_512_bytes() {
    let mut upload = LandscapeUpload::default();
    let rects = [
        PixelRect {
            x: 0,
            y: 0,
            width: 10,
            height: 3,
        },
        PixelRect {
            x: 16,
            y: 4,
            width: 64,
            height: 1,
        },
        PixelRect {
            x: 80,
            y: 8,
            width: 100,
            height: 5,
        },
        PixelRect {
            x: 200,
            y: 20,
            width: 1,
            height: 1,
        },
    ];
    let payloads: Vec<Vec<u8>> = rects
        .iter()
        .enumerate()
        .map(|(i, &r)| make_rgba(r, (i as u8 + 1) * 37))
        .collect();

    for (&rect, rgba) in rects.iter().zip(&payloads) {
        upload.add(rect, rgba);
    }

    assert_eq!(upload.copies.len(), rects.len());
    let mut expected_offset = 0usize;
    for (i, (&(rect, offset), rgba)) in upload.copies.iter().zip(&payloads).enumerate() {
        assert_eq!(rect, rects[i]);
        assert_eq!(offset % TEXTURE_COPY_OFFSET_ALIGNMENT as u64, 0);
        assert_eq!(offset as usize, expected_offset);

        let row = rect.width as usize * 4;
        let padded = LandscapeUpload::padded_row(rect);
        let base = offset as usize;
        for y in 0..rect.height as usize {
            let dst_row = base + y * padded;
            let src_row = y * row;
            assert_eq!(
                &upload.bytes[dst_row..dst_row + row],
                &rgba[src_row..src_row + row]
            );
            assert!(
                upload.bytes[dst_row + row..dst_row + padded]
                    .iter()
                    .all(|&b| b == 0)
            );
        }

        let end = base + rect.height as usize * padded;
        expected_offset = end.next_multiple_of(TEXTURE_COPY_OFFSET_ALIGNMENT);
        if i + 1 < rects.len() {
            assert!(upload.bytes[end..expected_offset].iter().all(|&b| b == 0));
        }
    }
}

#[test]
fn landscape_upload_clear_resets_offsets_and_skips_empty_rects() {
    let mut upload = LandscapeUpload::default();
    let rect = PixelRect {
        x: 2,
        y: 3,
        width: 10,
        height: 1,
    };
    let rgba = make_rgba(rect, 11);
    upload.add(rect, &rgba);
    upload.add(
        PixelRect {
            x: 0,
            y: 0,
            width: 0,
            height: 4,
        },
        &[],
    );
    upload.add(
        PixelRect {
            x: 0,
            y: 0,
            width: 4,
            height: 0,
        },
        &[],
    );
    upload.add(rect, &rgba);

    assert_eq!(upload.copies.len(), 2);
    assert_eq!(upload.copies[0].1, 0);
    assert_eq!(upload.copies[1].1, 512);

    upload.clear();
    assert!(upload.bytes.is_empty());
    assert!(upload.copies.is_empty());

    upload.add(rect, &rgba);
    upload.add(rect, &rgba);
    assert_eq!(upload.copies.len(), 2);
    assert_eq!(upload.copies[0].1, 0);
    assert_eq!(upload.copies[1].1, 512);
}

#[test]
fn landscape_upload_add_with_matches_add_and_preserves_512_byte_alignment() {
    let rects = [
        PixelRect {
            x: 1,
            y: 2,
            width: 13,
            height: 4,
        },
        PixelRect {
            x: 20,
            y: 10,
            width: 65,
            height: 3,
        },
        PixelRect {
            x: 0,
            y: 0,
            width: 0,
            height: 5,
        },
        PixelRect {
            x: 40,
            y: 30,
            width: 1,
            height: 1,
        },
    ];
    let mut via_add = LandscapeUpload::default();
    let mut via_with = LandscapeUpload::default();
    for (i, &rect) in rects.iter().enumerate() {
        let rgba = make_rgba(rect, (i as u8 + 3) * 29);
        via_add.add(rect, &rgba);
        let row = rect.width as usize * 4;
        via_with.add_with(rect, |dst, padded| {
            for (y, line) in rgba.chunks_exact(row).enumerate() {
                dst[y * padded..y * padded + row].copy_from_slice(line);
            }
        });
    }
    assert_eq!(via_add.copies, via_with.copies);
    assert_eq!(via_add.bytes, via_with.bytes);
    for &(_, offset) in &via_with.copies {
        assert_eq!(offset % TEXTURE_COPY_OFFSET_ALIGNMENT as u64, 0);
    }
}

fn synthetic_mesh(cell_w: u16, cell_h: u16, cells: Vec<mandrake_tag::mesh::Myth2Cell>) -> MeshTag {
    let tag = mandrake_common::FourCC::new(*b"test");
    MeshTag {
        mesh_id: tag,
        landscape_tag: tag,
        media_tag: mandrake_common::FourCC::new(*b"    "),
        submesh_w: cell_w / 32,
        submesh_h: cell_h / 32,
        cell_width: cell_w,
        cell_height: cell_h,
        total_cells: u32::from(cell_w) * u32::from(cell_h),
        mesh_offset: 0,
        mesh_size: 0,
        cells,
        palette_count: 0,
        palette_offset: 0,
        marker_count: 0,
        marker_offset: 0,
        palettes: Vec::new(),
        markers: Vec::new(),
        string_list_tag: None,
        overhead_tag: None,
        pregame_story_tag: None,
        postgame_tag: None,
        next_mesh_id: None,
        landscape_shading: mandrake_tag::LandscapeShading::default(),
        reverb: None,
    }
}

#[test]
fn deferred_landscape_tiles_defers_offscreen_and_flushes_on_pan() {
    let cell_w = 160u16;
    let cell_h = 160u16;
    let tex_w = u32::from(cell_w) * 8;
    let tex_h = u32::from(cell_h) * 8;
    let mesh = synthetic_mesh(cell_w, cell_h, Vec::new());
    let mut tiles = DeferredLandscapeTiles::from_mesh(&mesh, tex_w, tex_h);
    let mut camera = Camera::new([50.0, 0.0, -50.0], 20.0, 0.0, 0.7);
    let size = (1280, 720);

    let near_rect = PixelRect {
        x: 240,
        y: 240,
        width: 16,
        height: 16,
    };
    let far_rect = PixelRect {
        x: 1100,
        y: 1100,
        width: 24,
        height: 20,
    };
    let mut dirty = vec![near_rect, far_rect];
    tiles.filter_dirty(&mut dirty, &camera, size);
    assert!(dirty.contains(&near_rect), "visible rect stays dirty");
    assert!(
        !dirty.iter().any(|r| r.x >= 1000 && r.y >= 1000),
        "far off-screen rect is deferred"
    );
    assert!(tiles.deferred_count > 0);

    camera.target = [-58.0, 0.0, 58.0];
    let mut flushed = Vec::new();
    tiles.filter_dirty(&mut flushed, &camera, size);
    assert_eq!(
        flushed,
        vec![far_rect],
        "deferred sub-rect flushes tightly when entering the frustum"
    );
    assert_eq!(tiles.deferred_count, 0);
}

#[test]
fn deferred_landscape_tiles_matches_flipped_terrain_x() {
    let cell_w = 160u16;
    let cell_h = 224u16;
    let tex_w = u32::from(cell_w) * 8;
    let tex_h = u32::from(cell_h) * 8;
    let mut cells =
        vec![mandrake_tag::mesh::Myth2Cell::default(); usize::from(cell_w) * usize::from(cell_h)];
    for r in 0..usize::from(cell_h) {
        for c in 0..usize::from(cell_w) {
            let h = if c < 32 { 2048i16 } else { -1024i16 };
            cells[r * usize::from(cell_w) + c].physical_height = h;
            cells[r * usize::from(cell_w) + c].media_height = h;
        }
    }
    let mesh = synthetic_mesh(cell_w, cell_h, cells);
    let mut tiles = DeferredLandscapeTiles::from_mesh(&mesh, tex_w, tex_h);

    let half_w = f32::from(cell_w) * CELL_SIZE * 0.5;
    let half_d = f32::from(cell_h) * CELL_SIZE * 0.5;
    for (tx, ty) in [(0u32, 0u32), (19, 0), (0, 27), (19, 27), (5, 13)] {
        let aabb = tiles.aabbs[(ty * tiles.tiles_x + tx) as usize];
        assert!(aabb[0] < aabb[1] && aabb[2] < aabb[3] && aabb[4] < aabb[5]);
        let px0 = tx * DEFERRED_TILE_SIZE;
        let px1 = (px0 + DEFERRED_TILE_SIZE).min(tex_w);
        let py0 = ty * DEFERRED_TILE_SIZE;
        let py1 = (py0 + DEFERRED_TILE_SIZE).min(tex_h);
        for (px, py) in [(px0, py0), (px1, py0), (px0, py1), (px1, py1)] {
            let col = px as f32 / 8.0;
            let row = py as f32 / 8.0;
            let rx = half_w - col * CELL_SIZE;
            let rz = row * CELL_SIZE - half_d;
            assert!(
                rx >= aabb[0] && rx <= aabb[1],
                "tile ({tx},{ty}) X bounds {:?} missing render x {rx} (col {col})",
                &aabb[0..2]
            );
            assert!(
                rz >= aabb[4] && rz <= aabb[5],
                "tile ({tx},{ty}) Z bounds {:?} missing render z {rz} (row {row})",
                &aabb[4..6]
            );
        }
    }

    let size = (1280, 720);
    let low_px = PixelRect {
        x: 80,
        y: 880,
        width: 16,
        height: 16,
    };
    let high_px = PixelRect {
        x: 1184,
        y: 880,
        width: 16,
        height: 16,
    };

    let mut camera = Camera::new([70.0, 4.0, 0.0], 20.0, 0.0, 0.7);
    let mut dirty = vec![low_px, high_px];
    tiles.filter_dirty(&mut dirty, &camera, size);
    assert_eq!(dirty, vec![low_px], "low-px tile (+x) must stay visible");
    assert_eq!(
        tiles.deferred_count, 1,
        "high-px tile (-x) must be deferred"
    );

    camera.target = [-68.0, -2.0, 0.0];
    let mut dirty = vec![low_px];
    tiles.filter_dirty(&mut dirty, &camera, size);
    assert_eq!(dirty, vec![high_px], "high-px tile (-x) must flush on pan");
    assert_eq!(tiles.deferred_count, 1, "low-px tile (+x) must now defer");

    camera.target = [70.0, 4.0, 0.0];
    let mut discard = Vec::new();
    tiles.filter_dirty(&mut discard, &camera, size);
    assert_eq!(tiles.deferred_count, 0);

    let wide_offscreen = PixelRect {
        x: 1088,
        y: 896,
        width: 192,
        height: 64,
    };
    let mut dirty = vec![wide_offscreen];
    tiles.filter_dirty(&mut dirty, &camera, size);
    assert!(dirty.is_empty());
    assert_eq!(tiles.deferred_count, 3);

    camera.target = [-68.0, -2.0, 0.0];
    let mut flushed = Vec::new();
    tiles.filter_dirty(&mut flushed, &camera, size);
    assert_eq!(
        flushed,
        vec![wide_offscreen],
        "contiguous flushed tiles coalesce into one horizontal strip"
    );
    assert_eq!(tiles.deferred_count, 0);
}

#[test]
fn static_scenery_rebuild_coalesces_until_pending_scenery_hd_completes() {
    assert!(!should_rebuild_static_scenery(false, false, true, false));
    assert!(!should_rebuild_static_scenery(true, false, true, true));
    assert!(should_rebuild_static_scenery(true, false, true, false));
    assert!(should_rebuild_static_scenery(true, true, true, true));
    assert!(should_rebuild_static_scenery(true, false, false, true));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn try_new_returns_none_immediately_when_progress_is_cancelled() {
    let Some((device, queue)) = crate::tests::test_gpu() else {
        return;
    };
    let progress = crate::startup::LoadProgress::default();
    progress.cancel();
    let archive = TagArchive::from_tfl_tags("empty", Vec::new());
    let mesh = synthetic_mesh(4, 4, vec![Default::default(); 16]);
    let connectors = MeshConnectorList::default();
    let sim = Simulation::new(0);
    let rig = Myth2RenderRig::try_new(
        device,
        queue,
        RigBuildSpec {
            output_size: (64, 64),
            scene_format: wgpu::TextureFormat::Rgba8UnormSrgb,
            interface_format: wgpu::TextureFormat::Rgba8Unorm,
            resolution_scale: 1.0,
            reflection_soft_edge: false,
            fire_enhanced: false,
            ao_config: mandrake_render::GtaoConfig::default(),
            sun_shadow_strength: None,
            water: None,
            terrain_texture: None,
            water_color_texture: None,
            landscape_detail: None,
            detail_textures: false,
            detail_packs: &[],
            hd_sprites: false,
            hd_sprite_packs: &[],
            async_streaming: false,
            stream_budget_mb: 4.0,
            archive: &archive,
            large_archive: None,
            mesh_tag: &mesh,
            connectors: &connectors,
            interface_collection: None,
            interface_colors: None,
            scenery_objects: scenery::SceneryObjects::default(),
            sim: &sim,
            camera_eye: [0.0, 10.0, 0.0],
            mode: RigBuildMode::Incremental,
            progress: Some(&progress),
            m3_map: None,
        },
        None,
    );
    assert!(rig.is_none(), "cancelled RigBuildSpec must return None");
}
