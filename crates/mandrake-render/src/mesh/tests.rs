use super::build::{
    MEDIA_WRITE_GAP, cell_render_height, cols_half, detail_occluder_depth, write_runs,
};
use super::media_scatter::{
    MEDIA_SCATTER_SHADER_SRC, MediaMid, MediaSchedule, collect_dirty_media_runs,
    collect_sorted_runs, media_vertex_render_position, move_media_mids, move_media_mids_tracked,
    move_media_vertices_tracked, supports_compute_scatter,
};
use super::occluder::{move_occluder_triangles, move_occluder_triangles_tracked};
use super::*;
use crate::media::MediaSurface;
use crate::vertex::{OccluderVertex, TerrainVertex};
use core::ops::Range;
use mandrake_tag::mesh::{LOD_MEDIA_SHIFT, MeshLod};

#[test]
fn moved_occluder_triangles_equal_building_them_again() {
    let vertex = |x: f32| TerrainVertex {
        position: [x, 2.0 * x, 3.0 * x],
        uv: [0.0; 2],
        cell_flags: 0,
    };
    let mut vertices: Vec<TerrainVertex> = (0..5).map(|i| vertex(i as f32)).collect();
    let indices = [0, 1, 2, 2, 3, 4, 4, 0, 1];
    let positions = |v: &[TerrainVertex]| v.iter().map(|v| v.position).collect::<Vec<_>>();
    let mut occluders = OccluderVertex::from_triangles(&positions(&vertices), &indices);
    vertices[3] = vertex(9.0);
    let depth: Vec<OccluderDepth> = indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| OccluderDepth::corners(*t))
        .collect();
    move_occluder_triangles(&vertices, &indices, &depth, &[1], &mut occluders);
    let want = OccluderVertex::from_triangles(&positions(&vertices), &indices);
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(&occluders),
        bytemuck::cast_slice::<_, u8>(&want),
    );
}

#[test]
fn write_runs_cover_every_item_and_join_near_neighbours() {
    let runs = |items: &[u32], gap| -> Vec<(u32, u32)> {
        write_runs(items, gap)
            .into_iter()
            .map(|r| (r.start, r.end))
            .collect()
    };
    assert!(runs(&[], 4).is_empty());
    assert_eq!(runs(&[7], 4), [(7, 8)]);
    assert_eq!(runs(&[1, 2, 7, 13], 4), [(1, 8), (13, 14)]);
    assert_eq!(runs(&[1, 2, 3], 0), [(1, 4)]);
    assert_eq!(runs(&[1, 3], 0), [(1, 2), (3, 4)]);
}

#[test]
fn media_triangles_do_not_occlude() {
    assert!(!is_media_triangle(0x0000, 0));
    assert!(!is_media_triangle(0x0000, 1));
    assert!(is_media_triangle(0x0800, 0));
    assert!(!is_media_triangle(0x0800, 1));
    assert!(!is_media_triangle(0x1000, 0));
    assert!(is_media_triangle(0x1000, 1));
    assert!(is_media_triangle(0x3922, 0) && is_media_triangle(0x3922, 1));
}

#[test]
fn test_terrain_grid_generation() {
    let (vertices, indices) = TerrainMesh::generate_grid(4, 4, 2.0, |c, r| (c as f32) + (r as f32));

    assert_eq!(vertices.len(), 25);
    assert_eq!(indices.len(), 96);
}

#[test]
fn test_cell_render_height_elevation_and_bank_calibration() {
    let water_cell = mandrake_tag::mesh::Myth2Cell {
        physical_height: -700,
        normal: 0,
        flags: 0x3d00,
        first_object_index: -1,
        media_height: -512,
        model_index: -1,
    };
    assert_eq!(cell_render_height(&water_cell, 0), -512.0 / 512.0);

    let bank_cell = mandrake_tag::mesh::Myth2Cell {
        physical_height: -408,
        normal: 0,
        flags: 0x2100,
        first_object_index: -1,
        media_height: -512,
        model_index: -1,
    };
    assert_eq!(cell_render_height(&bank_cell, 0), -512.0 / 512.0);

    let windmill_cell = mandrake_tag::mesh::Myth2Cell {
        physical_height: -384,
        normal: 0,
        flags: 0,
        first_object_index: -1,
        media_height: 0,
        model_index: 768,
    };
    assert_eq!(cell_render_height(&windmill_cell, 0), -384.0 / 512.0);
}

#[test]
fn test_water_shoreline_triangle_calibration_synthetic() {
    let mesh = mandrake_tag::MeshTag {
        mesh_id: mandrake_common::FourCC::new(*b"test"),
        landscape_tag: mandrake_common::FourCC::new(*b"land"),
        media_tag: mandrake_common::FourCC::new(*b"wate"),
        submesh_w: 1,
        submesh_h: 1,
        cell_width: 2,
        cell_height: 2,
        total_cells: 4,
        mesh_offset: 0,
        mesh_size: 48,
        cells: vec![
            mandrake_tag::mesh::Myth2Cell {
                physical_height: 50,
                normal: 0,
                flags: 0x1800,
                first_object_index: -1,
                media_height: 0,
                model_index: -1,
            },
            mandrake_tag::mesh::Myth2Cell {
                physical_height: 50,
                normal: 0,
                flags: 0x0800,
                first_object_index: -1,
                media_height: 0,
                model_index: -1,
            },
            mandrake_tag::mesh::Myth2Cell {
                physical_height: -50,
                normal: 0,
                flags: 0x1000,
                first_object_index: -1,
                media_height: 0,
                model_index: -1,
            },
            mandrake_tag::mesh::Myth2Cell {
                physical_height: 50,
                normal: 0,
                flags: 0x2100,
                first_object_index: -1,
                media_height: 0,
                model_index: -1,
            },
        ],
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
        landscape_shading: Default::default(),
        reverb: None,
    };

    assert!(media_vertices(&mesh, 0).is_empty());
    let mut wet = mesh.clone();
    wet.cells[3].flags = 0x1d00;
    wet.cells[3].media_height = -512;
    assert_eq!(
        media_vertices(&wet, 0),
        [MediaVertex {
            index: 4,
            col: 1,
            row: 1,
            media_height: -512
        }]
    );
    wet.cells[3].model_index = 2;
    assert_eq!(media_vertices(&wet, 0).len(), 1);
    assert!(media_vertices(&wet, crate::media::MESH_FLAG_MODEL_CELLS_NOT_MEDIA).is_empty());

    let c00 = mesh.cell_at(0, 0).unwrap();
    assert!((c00.flags & 0x0800) != 0);
    assert!((c00.flags & 0x1000) != 0);

    let c10 = mesh.cell_at(1, 0).unwrap();
    assert!((c10.flags & 0x0800) != 0);
    assert!((c10.flags & 0x1000) == 0);

    let c01 = mesh.cell_at(0, 1).unwrap();
    assert!((c01.flags & 0x0800) == 0);
    assert!((c01.flags & 0x1000) != 0);

    let c11 = mesh.cell_at(1, 1).unwrap();
    assert!((c11.flags & 0x1800) == 0);
    assert_eq!(cell_render_height(c11, 0), 0.0);
    assert_eq!(cell_render_height(c00, 0), 50.0 / 512.0);
}

#[test]
fn detail_block_is_always_the_fan() {
    let word = 0x00f0 | 0b1011 << LOD_MEDIA_SHIFT;
    assert_eq!(lod_block_triangles(word, 0, 0).len(), 2);
    let halves = detail_block_halves(word);
    assert_eq!(halves.len(), 8);
    let media: Vec<bool> = halves.iter().map(|h| h.media).collect();
    assert_eq!(media, [true, true, true, false, false, false, false, false]);
    assert_eq!(
        halves.iter().map(|h| (h.cell, h.slot)).collect::<Vec<_>>(),
        [
            ((1, 0), 0),
            ((0, 0), 1),
            ((1, 1), 0),
            ((1, 0), 1),
            ((0, 1), 0),
            ((1, 1), 1),
            ((0, 0), 0),
            ((0, 1), 1),
        ]
    );
    assert_eq!(halves[0].corners, [(1, 1), (2, 0), (1, 0)]);
    assert_eq!(halves[1].corners, [(1, 1), (1, 0), (0, 0)]);
    let halves = detail_block_halves(0x00e0);
    assert_eq!(halves.len(), 6);
    assert!(!halves.iter().any(|h| h.cell == (0, 0)));
}

#[test]
fn media_mid_follows_its_corners() {
    let mut vertices = vec![TerrainVertex::new([0.0; 3], [0.0; 2], 0); 2];
    let water = MediaVertex {
        index: 9,
        col: 4,
        row: 2,
        media_height: -512,
    };
    let mids = [MediaMid {
        index: 1,
        corners: [Ok(water), Err([2.0, 0.0, 4.0])],
    }];
    let at = |h: f32| move |_: &MediaVertex| [0.0, h, 0.0];
    assert!(move_media_mids(&mut vertices, &mids, at(-1.0)));
    assert_eq!(vertices[1].position, [1.0, -0.5, 2.0]);
    assert!(!move_media_mids(&mut vertices, &mids, at(-1.0)));
    assert!(move_media_mids(&mut vertices, &mids, at(1.0)));
    assert_eq!(vertices[1].position, [1.0, 0.5, 2.0]);
    assert_eq!(vertices[0].position, [0.0; 3]);
}

#[test]
fn detail_block_averages_unsubdivided_midpoints() {
    for (col, row, centre) in [
        (0, 0, [(2, 2), (0, 0)]),
        (2, 0, [(2, 0), (0, 2)]),
        (0, 2, [(2, 0), (0, 2)]),
        (2, 2, [(2, 2), (0, 0)]),
    ] {
        let moved = detail_block_averaged(0x00f0, col, row);
        assert_eq!(moved.len(), 5);
        assert_eq!(moved[4], ((1, 1), centre));
        let plain = lod_block_triangles(0x00f0, col, row);
        assert!(plain[0].corners.contains(&centre[0]) && plain[0].corners.contains(&centre[1]));
    }
    assert_eq!(
        detail_block_averaged(0x00f9, 0, 0),
        [((2, 1), [(2, 2), (2, 0)]), ((1, 2), [(0, 2), (2, 2)])]
    );
    assert!(detail_block_averaged(0x00ff, 0, 0).is_empty());
}

#[test]
fn detail_halves_share_the_plain_triangles_depth() {
    for (col, row) in [(0, 0), (2, 0)] {
        let plain = lod_block_triangles(0x00f0, col, row);
        for h in detail_block_halves(0x00f0) {
            let g = detail_depth_group(0x00f0, col, row, h.side, h.slot) as usize;
            assert!(g < 2);
            let tri = plain[g].corners;
            let inside = |(c, r): (u32, u32)| {
                tri.contains(&(c, r))
                    || [(0, 1), (1, 2), (2, 0)].iter().any(|&(i, j)| {
                        let (a, b) = (tri[i], tri[j]);
                        (a.0 + b.0, a.1 + b.1) == (2 * c, 2 * r)
                    })
            };
            assert!(h.corners.iter().all(|&p| inside(p)), "{col},{row} {h:?}");
        }
    }
    let groups: Vec<u32> = detail_block_halves(0x00f9)
        .iter()
        .map(|h| detail_depth_group(0x00f9, 0, 0, h.side, h.slot))
        .collect();
    assert_eq!(groups, [4, 5, 1, 1, 2, 2, 10, 11]);
}

#[test]
fn coarse_block_is_two_triangles() {
    let t = lod_block_triangles(0x00f0, 0, 0);
    assert_eq!(
        t.iter().map(|t| t.corners).collect::<Vec<_>>(),
        [[(2, 2), (2, 0), (0, 0)], [(0, 0), (0, 2), (2, 2)]]
    );
    assert!(t.iter().all(|t| !t.media));
    let t = lod_block_triangles(0x01f0, 2, 0);
    assert_eq!(
        t.iter().map(|t| t.corners).collect::<Vec<_>>(),
        [[(2, 0), (0, 0), (0, 2)], [(0, 2), (2, 2), (2, 0)]]
    );
    assert!(t.iter().all(|t| t.media));
    assert_eq!(lod_block_triangles(0x00f0, 2, 2)[0].corners[0], (2, 2));
    assert_eq!(lod_block_triangles(0x00f0, 0, 2)[0].corners[0], (2, 0));
}

#[test]
fn fan_block_skips_unsubdivided_midpoint() {
    let word = 0x0001 | 0x0010 | 0x0020 | 0x0080 | (1 << 9) | (1 << 12);
    let t = lod_block_triangles(word, 0, 0);
    let corners: Vec<_> = t.iter().map(|t| (t.corners, t.media)).collect();
    assert_eq!(
        corners,
        [
            ([(1, 1), (2, 0), (1, 0)], true),
            ([(1, 1), (1, 0), (0, 0)], false),
            ([(1, 1), (2, 2), (2, 0)], false),
            ([(1, 1), (0, 2), (2, 2)], true),
            ([(1, 1), (0, 0), (0, 2)], false),
        ]
    );
    let t = lod_block_triangles(0x00bf, 0, 0);
    assert_eq!(t.len(), 6);
    assert!(!t.iter().any(|t| t.corners == [(1, 1), (2, 2), (2, 1)]));
    assert!(!t.iter().any(|t| t.corners == [(1, 1), (1, 2), (2, 2)]));
    assert_eq!(lod_block_triangles(0x00ff, 0, 0).len(), 8);
}

#[test]
fn dirty_media_runs_skip_unchanged_vertices_and_occluders() {
    let mut vertices: Vec<TerrainVertex> = (0..30)
        .map(|i| TerrainVertex::new([i as f32, 0.0, 0.0], [0.0; 2], 0))
        .collect();
    let media = vec![
        MediaVertex {
            index: 1,
            col: 0,
            row: 0,
            media_height: 0,
        },
        MediaVertex {
            index: 20,
            col: 1,
            row: 0,
            media_height: 0,
        },
        MediaVertex {
            index: u32::MAX,
            col: 2,
            row: 0,
            media_height: 0,
        },
    ];
    let mut moved = Vec::new();
    assert!(move_media_vertices_tracked(
        &mut vertices,
        &media,
        |v| {
            if v.index == 20 {
                [20.0, 1.0, 0.0]
            } else {
                [v.index as f32, 0.0, 0.0]
            }
        },
        &mut moved,
    ));
    assert_eq!(moved, vec![20]);
    let mut runs = Vec::new();
    collect_dirty_media_runs(&mut moved, MEDIA_WRITE_GAP, &mut runs);
    assert_eq!(runs, vec![20..21]);

    moved.clear();
    assert!(!move_media_vertices_tracked(
        &mut vertices,
        &media,
        |v| {
            if v.index == 20 {
                [20.0, 1.0, 0.0]
            } else {
                [v.index as f32, 0.0, 0.0]
            }
        },
        &mut moved,
    ));
    collect_dirty_media_runs(&mut moved, MEDIA_WRITE_GAP, &mut runs);
    assert!(runs.is_empty());

    let indices = [0, 1, 2, 19, 20, 21];
    let positions: Vec<[f32; 3]> = vertices.iter().map(|v| v.position).collect();
    let mut occluders = OccluderVertex::from_triangles(&positions, &indices);
    let depth: Vec<OccluderDepth> = indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| OccluderDepth::corners(*t))
        .collect();
    let mut changed_occ = Vec::new();
    move_occluder_triangles_tracked(
        &vertices,
        &indices,
        &depth,
        &[0, 1],
        &mut occluders,
        &mut changed_occ,
    );
    assert!(changed_occ.is_empty());

    vertices[20].position = [20.0, 2.5, 0.0];
    move_occluder_triangles_tracked(
        &vertices,
        &indices,
        &depth,
        &[0, 1],
        &mut occluders,
        &mut changed_occ,
    );
    assert_eq!(changed_occ, vec![1]);
}

fn test_block_on<F: std::future::Future>(future: F) -> F::Output {
    let mut f = std::pin::pin!(future);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

fn test_gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    static INIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter =
        test_block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
    test_block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .ok()
}

fn test_sine_table() -> [i16; 1024] {
    core::array::from_fn(|i| ((i as f32 / 1024.0 * core::f32::consts::TAU).sin() * 16384.0) as i16)
}

fn synthetic_water_mesh(cols: u16, rows: u16) -> (mandrake_tag::MeshTag, MeshLod) {
    let w = usize::from(cols);
    let h = usize::from(rows);
    let mut cells = vec![mandrake_tag::mesh::Myth2Cell::default(); w * h];
    for r in 0..h {
        for c in 0..w {
            let wet = c < w - 2 && r < h - 2;
            let partial = c == w - 2 && r < h - 2;
            let shore = !wet && !partial && c < w - 1 && r < h - 1;
            cells[r * w + c] = mandrake_tag::mesh::Myth2Cell {
                physical_height: if wet || partial { -700 } else { 128 },
                flags: if wet {
                    0x3d00
                } else if partial {
                    0x0d00
                } else if shore {
                    0x2100
                } else {
                    0
                },
                first_object_index: -1,
                media_height: -512,
                model_index: -1,
                ..Default::default()
            };
        }
    }
    let bw = w / 2;
    let bh = h / 2;
    let mut words = Vec::with_capacity(bw * bh);
    for by in 0..bh {
        for bx in 0..bw {
            let f = |dc: usize, dr: usize| cells[(2 * by + dr) * w + (2 * bx + dc)].flags;
            let media_bits =
                mandrake_tag::mesh::lod_media_bits_from_cells(f(0, 0), f(1, 0), f(1, 1), f(0, 1));
            let edges = if (bx + by) % 2 == 0 { 0x0000 } else { 0x000f };
            words.push(edges | 0x00f0 | media_bits);
        }
    }
    let mesh = mandrake_tag::MeshTag {
        mesh_id: mandrake_common::FourCC::new(*b"test"),
        landscape_tag: mandrake_common::FourCC::new(*b"land"),
        media_tag: mandrake_common::FourCC::new(*b"wate"),
        submesh_w: 1,
        submesh_h: 1,
        cell_width: cols,
        cell_height: rows,
        total_cells: (w * h) as u32,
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
        landscape_shading: Default::default(),
        reverb: None,
    };
    let lod = MeshLod {
        block_width: bw,
        block_height: bh,
        words,
    };
    (mesh, lod)
}

fn empty_landscape_detail(cols: u16, rows: u16) -> crate::detail::LandscapeDetail {
    let w = u32::from(cols);
    let h = u32::from(rows);
    crate::detail::LandscapeDetail {
        table: crate::detail::DetailLayerTable {
            width: w,
            height: h,
            entries: Vec::new(),
            cell_entries: vec![0; (w * h) as usize],
            triangle_entries: vec![0; (w * h * 2) as usize],
            words: vec![[crate::detail::DETAIL_WORD_MIXED; 2]; (w * h) as usize],
        },
        textures: Vec::new(),
        entry_layers: Vec::new(),
    }
}

#[test]
fn media_scatter_shader_validates() {
    let module =
        naga::front::wgsl::parse_str(MEDIA_SCATTER_SHADER_SRC).expect("media_scatter.wgsl parse");
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .expect("media_scatter.wgsl should validate under Capabilities::empty()");
}

#[test]
fn detail_media_schedule_matches_reference_across_ticks() {
    let (mesh, lod) = synthetic_water_mesh(8, 8);
    let detail = empty_landscape_detail(8, 8);
    let sine = test_sine_table();
    let wavy = MediaSurface {
        mesh_flags: 0,
        wobble: crate::media::MediaWobble {
            amplitude: [0x33, 0x22, 0x66],
            frequency: [0x100, 0x180, 0x200],
        },
    };
    let geometry = crate::detail::detail_landscape_geometry(
        &mesh,
        1.0,
        wavy.mesh_flags,
        Some(&lod),
        &detail.table,
    );
    let n = geometry.vertices.len();
    let num_media_indices = geometry.num_media_triangles * 3;
    let (half_w, half_d) = cols_half(&mesh, 1.0);
    let vw = u32::from(mesh.cell_width) + 1;

    let by_grid: std::collections::HashMap<u32, MediaVertex> =
        media_vertices(&mesh, wavy.mesh_flags)
            .into_iter()
            .map(|v| (v.index, v))
            .collect();
    let mut ref_media_verts = Vec::new();
    let mut ref_media_mids = Vec::new();
    for (i, corner) in geometry.corners.iter().enumerate() {
        let index = i as u32;
        match corner.averaged {
            None => {
                if let Some(v) = by_grid.get(&(corner.row * vw + corner.col)).copied() {
                    ref_media_verts.push(MediaVertex { index, ..v });
                }
            }
            Some(pair) => {
                let corners = pair.map(|(c, r)| {
                    by_grid.get(&(r * vw + c)).copied().ok_or_else(|| {
                        let cx = (c as usize).min(mesh.cell_width as usize - 1);
                        let cy = (r as usize).min(mesh.cell_height as usize - 1);
                        let cell = mesh.cell_at(cx, cy).copied().unwrap_or_default();
                        [
                            half_w - c as f32,
                            cell_render_height(&cell, wavy.mesh_flags),
                            r as f32 - half_d,
                        ]
                    })
                });
                if corners.iter().any(|c| c.is_ok()) {
                    ref_media_mids.push(MediaMid { index, corners });
                }
            }
        }
    }
    assert!(!ref_media_verts.is_empty());
    assert!(!ref_media_mids.is_empty());

    let occluder_indices: Vec<u32> = (num_media_indices..n as u32).collect();
    let occluder_depth = detail_occluder_depth(&mesh, &geometry);
    let mut is_media = vec![false; n];
    for i in ref_media_verts
        .iter()
        .map(|v| v.index)
        .chain(ref_media_mids.iter().map(|m| m.index))
    {
        is_media[i as usize] = true;
    }
    let media_occ_tris: Vec<u32> = occluder_indices
        .as_chunks::<3>()
        .0
        .iter()
        .zip(&occluder_depth)
        .enumerate()
        .filter(|(_, (tri, depth))| {
            !depth.0.is_empty()
                && (tri.iter().any(|&i| is_media[i as usize])
                    || depth
                        .0
                        .iter()
                        .any(|p| matches!(*p, DepthPoint::Vertex(i) if is_media[i as usize])))
        })
        .map(|(t, _)| t as u32)
        .collect();
    assert!(!media_occ_tris.is_empty());

    let mut ref_verts = geometry.vertices.clone();
    let mut opt_verts = geometry.vertices.clone();
    let mut ref_occs =
        vec![<OccluderVertex as bytemuck::Zeroable>::zeroed(); occluder_indices.len() / 3 * 3];
    let all_occ: Vec<u32> = (0..occluder_depth.len() as u32).collect();
    move_occluder_triangles(
        &ref_verts,
        &occluder_indices,
        &occluder_depth,
        &all_occ,
        &mut ref_occs,
    );
    let mut opt_occs = ref_occs.clone();

    let mut schedule = MediaSchedule::build(
        &ref_media_verts,
        &ref_media_mids,
        &media_occ_tris,
        &occluder_depth,
    );
    assert!(schedule.grids.len() < ref_media_verts.len());
    assert!(schedule.mids.len() < ref_media_mids.len());

    for tick in [0, 1, 2, 17, 100] {
        let mut ref_moved_v = Vec::new();
        let mut ref_moved_o = Vec::new();
        let pos_fn = |v: &MediaVertex| {
            media_vertex_render_position(v, Some(wavy), 1.0, half_w, half_d, tick, &sine)
        };
        let moved_m =
            move_media_mids_tracked(&mut ref_verts, &ref_media_mids, pos_fn, &mut ref_moved_v);
        let moved_v =
            move_media_vertices_tracked(&mut ref_verts, &ref_media_verts, pos_fn, &mut ref_moved_v);
        if moved_m || moved_v {
            move_occluder_triangles_tracked(
                &ref_verts,
                &occluder_indices,
                &occluder_depth,
                &media_occ_tris,
                &mut ref_occs,
                &mut ref_moved_o,
            );
        }
        let mut ref_vruns = Vec::new();
        let mut ref_oruns = Vec::new();
        collect_dirty_media_runs(&mut ref_moved_v, MEDIA_WRITE_GAP, &mut ref_vruns);
        collect_dirty_media_runs(&mut ref_moved_o, MEDIA_WRITE_GAP / 3, &mut ref_oruns);

        let changed = schedule.compute_positions(Some(wavy), 1.0, half_w, half_d, tick, &sine);
        assert!(changed);
        let mut opt_vruns = Vec::new();
        let mut cur: Option<Range<u32>> = None;
        for &s in &schedule.scatters {
            let pos = schedule.positions[s.src as usize];
            let dst = &mut opt_verts[s.dst as usize].position;
            if *dst != pos {
                *dst = pos;
                match &mut cur {
                    Some(run) if s.dst - run.end <= MEDIA_WRITE_GAP => run.end = s.dst + 1,
                    Some(run) => {
                        opt_vruns.push(run.clone());
                        *run = s.dst..s.dst + 1;
                    }
                    None => cur = Some(s.dst..s.dst + 1),
                }
            }
        }
        if let Some(run) = cur {
            opt_vruns.push(run);
        }
        let mut opt_moved_o = Vec::new();
        move_occluder_triangles_tracked(
            &opt_verts,
            &occluder_indices,
            &occluder_depth,
            &schedule.occluder_triangles,
            &mut opt_occs,
            &mut opt_moved_o,
        );
        let mut opt_oruns = Vec::new();
        collect_sorted_runs(&opt_moved_o, MEDIA_WRITE_GAP / 3, &mut opt_oruns);

        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&opt_verts),
            bytemuck::cast_slice::<_, u8>(&ref_verts),
            "tick {tick}: vertex bytes differ"
        );
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&opt_occs),
            bytemuck::cast_slice::<_, u8>(&ref_occs),
            "tick {tick}: occluder bytes differ"
        );
        assert_eq!(opt_vruns, ref_vruns, "tick {tick}: vertex runs differ");
        assert_eq!(opt_oruns, ref_oruns, "tick {tick}: occluder runs differ");
    }

    let still = MediaSurface::default();
    let mut still_schedule = MediaSchedule::build(
        &ref_media_verts,
        &ref_media_mids,
        &media_occ_tris,
        &occluder_depth,
    );
    assert!(still_schedule.compute_positions(Some(still), 1.0, half_w, half_d, 0, &sine));
    assert!(!still_schedule.compute_positions(Some(still), 1.0, half_w, half_d, 1, &sine));
}

#[test]
fn detail_media_plan_excludes_unused_spare_occluders() {
    let Some((device, _)) = test_gpu() else {
        return;
    };
    let (mesh, lod) = synthetic_water_mesh(6, 6);
    let detail = empty_landscape_detail(6, 6);
    let wavy = MediaSurface {
        mesh_flags: 0,
        wobble: crate::media::MediaWobble {
            amplitude: [0x20, 0x20, 0x40],
            frequency: [0x100, 0x100, 0x200],
        },
    };
    let terrain = TerrainMesh::from_mesh_tag_detailed(
        &device,
        &mesh,
        1.0,
        Some(wavy),
        Some(&lod),
        Some(&detail),
    );
    let live_occluders = terrain.num_occluder_vertices / 3;
    assert!(
        terrain
            .media_occluder_triangles
            .iter()
            .all(|&t| t < live_occluders && !terrain.occluder_depth[t as usize].0.is_empty()),
        "unused spare occluder slots must not enter media_occluder_triangles"
    );
}

fn readback_vertex_buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mesh: &TerrainMesh,
) -> Vec<u8> {
    let size = mesh.vertex_buffer.size();
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Vertex Readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(&mesh.vertex_buffer, 0, &readback, 0, size);
    queue.submit(std::iter::once(encoder.finish()));
    let slice = readback.slice(..);
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done_cb = done.clone();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        res.expect("readback map");
        done_cb.store(true, std::sync::atomic::Ordering::Release);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    assert!(done.load(std::sync::atomic::Ordering::Acquire));
    let out = slice.get_mapped_range().expect("mapped range").to_vec();
    readback.unmap();
    out
}

#[test]
fn gpu_compute_scatter_matches_cpu_and_survives_ripples() {
    let Some((device, queue)) = test_gpu() else {
        return;
    };
    let (mesh, lod) = synthetic_water_mesh(24, 24);
    let detail = empty_landscape_detail(24, 24);
    let sine = test_sine_table();
    let wavy = MediaSurface {
        mesh_flags: 0,
        wobble: crate::media::MediaWobble {
            amplitude: [0x33, 0x22, 0x66],
            frequency: [0x100, 0x180, 0x200],
        },
    };

    for with_detail in [None, Some(&detail)] {
        let mut terrain = TerrainMesh::from_mesh_tag_detailed(
            &device,
            &mesh,
            1.0,
            Some(wavy),
            Some(&lod),
            with_detail,
        );
        for tick in [1, 5, 19] {
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            terrain.update_media(&device, &queue, &mut encoder, tick, &sine);
            queue.submit(std::iter::once(encoder.finish()));
            if supports_compute_scatter(&device) {
                assert!(
                    terrain
                        .media_schedule
                        .as_ref()
                        .is_some_and(|s| s.gpu.is_some()),
                    "expected GPU scatter path on 24x24 water mesh"
                );
            }
            let gpu_bytes = readback_vertex_buffer(&device, &queue, &terrain);
            let cpu_bytes: &[u8] = bytemuck::cast_slice(terrain.cpu_buffers().0);
            assert_eq!(
                gpu_bytes,
                cpu_bytes,
                "detail={} tick={tick}: GPU vertex buffer differs from CPU",
                with_detail.is_some()
            );
        }

        let mut moved_mesh = mesh.clone();
        let mut changes = Vec::new();
        for r in 4..10usize {
            for c in 4..10usize {
                let i = r * usize::from(mesh.cell_width) + c;
                moved_mesh.cells[i].physical_height += 64;
                moved_mesh.cells[i].media_height += 32;
                changes.push((
                    i,
                    moved_mesh.cells[i].physical_height,
                    moved_mesh.cells[i].media_height,
                ));
            }
        }
        terrain.apply_cell_heights(&queue, &changes, &sine);
        let mut next_lod = lod.clone();
        make_cell_region_high_lod(&mut next_lod, 4, 4, 9, 9);
        terrain
            .apply_lod_words(&device, &queue, Some(&next_lod), &sine)
            .expect("spare slots");

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        terrain.update_media(&device, &queue, &mut encoder, 25, &sine);
        queue.submit(std::iter::once(encoder.finish()));

        let gpu_bytes = readback_vertex_buffer(&device, &queue, &terrain);
        let cpu_bytes: &[u8] = bytemuck::cast_slice(terrain.cpu_buffers().0);
        assert_eq!(
            gpu_bytes,
            cpu_bytes,
            "detail={}: GPU vertex buffer differs after ripple + LOD change",
            with_detail.is_some()
        );
    }
}

#[test]
fn spatial_chunks_cover_all_triangles_and_contain_every_vertex() {
    let (vertices, indices) = TerrainMesh::generate_grid(48, 36, 1.0, |c, r| {
        ((c as f32 * 0.2).sin() + (r as f32 * 0.15).cos()) * 2.0
    });
    let (chunked, chunks) = partition_terrain_spatial_chunks(
        &vertices,
        &indices,
        TERRAIN_SHADOW_CHUNK_CELLS,
        [0.0, 0.0],
    );
    assert_eq!(chunked.len(), indices.len());
    assert!(
        chunks.len() >= 6,
        "expected multiple 16x16 chunks, got {}",
        chunks.len()
    );

    let mut cursor = 0u32;
    for chunk in &chunks {
        assert_eq!(chunk.index_start, cursor);
        assert!(chunk.index_count > 0 && chunk.index_count % 3 == 0);
        cursor += chunk.index_count;
        let start = chunk.index_start as usize;
        let end = start + chunk.index_count as usize;
        for tri in chunked[start..end].as_chunks::<3>().0 {
            for &idx in tri {
                let p = vertices[idx as usize].position;
                assert!(p[0] >= chunk.min_x && p[0] <= chunk.max_x);
                assert!(p[2] >= chunk.min_z && p[2] <= chunk.max_z);
            }
        }
    }
    assert_eq!(cursor as usize, chunked.len());

    let mut orig_tris: Vec<[u32; 3]> = indices.as_chunks::<3>().0.to_vec();
    let mut chunked_tris: Vec<[u32; 3]> = chunked.as_chunks::<3>().0.to_vec();
    orig_tris.sort_unstable();
    chunked_tris.sort_unstable();
    assert_eq!(chunked_tris, orig_tris);
}

#[test]
fn spatial_chunk_culling_matches_light_aabb_and_face_frustums() {
    let (vertices, indices) = TerrainMesh::generate_grid(64, 64, 1.0, |_, _| 0.0);
    let (chunked, chunks) = partition_terrain_spatial_chunks(
        &vertices,
        &indices,
        TERRAIN_SHADOW_CHUNK_CELLS,
        [0.0, 0.0],
    );
    assert_eq!(chunks.len(), 16);

    let origin = [4.0f32, 1.5, -5.0];
    let z_near = 0.42f32;
    let z_far = 8.0f32;
    let tan_half_x = 1.04f32;

    let light_hits: Vec<&TerrainSpatialChunk> = chunks
        .iter()
        .filter(|c| c.intersects_light_xz(origin, z_far))
        .collect();
    assert!(
        !light_hits.is_empty() && light_hits.len() < chunks.len(),
        "light should hit a strict subset of chunks: {}/{}",
        light_hits.len(),
        chunks.len()
    );

    for chunk in &chunks {
        let start = chunk.index_start as usize;
        let end = start + chunk.index_count as usize;
        let tri_hits_box = chunked[start..end].as_chunks::<3>().0.iter().any(|tri| {
            let mut tmin_x = f32::INFINITY;
            let mut tmax_x = f32::NEG_INFINITY;
            let mut tmin_z = f32::INFINITY;
            let mut tmax_z = f32::NEG_INFINITY;
            for &idx in tri {
                let p = vertices[idx as usize].position;
                tmin_x = tmin_x.min(p[0]);
                tmax_x = tmax_x.max(p[0]);
                tmin_z = tmin_z.min(p[2]);
                tmax_z = tmax_z.max(p[2]);
            }
            tmax_x >= origin[0] - z_far
                && tmin_x <= origin[0] + z_far
                && tmax_z >= origin[2] - z_far
                && tmin_z <= origin[2] + z_far
        });
        if tri_hits_box {
            assert!(chunk.intersects_light_xz(origin, z_far));
        }
    }

    let mut total_face_hits = 0usize;
    for face in 0..4usize {
        let mut face_hits = 0usize;
        for chunk in &chunks {
            let hit = chunk.intersects_point_shadow_face(origin, face, z_near, z_far, tan_half_x);
            if hit {
                face_hits += 1;
            }
            let start = chunk.index_start as usize;
            let end = start + chunk.index_count as usize;
            for tri in chunked[start..end].as_chunks::<3>().0 {
                let any_vertex_in_face = tri.iter().any(|&idx| {
                    let p = vertices[idx as usize].position;
                    let dx = p[0] - origin[0];
                    let dz = p[2] - origin[2];
                    let (fwd, lat) = match face {
                        0 => (dx, dz),
                        1 => (-dx, -dz),
                        2 => (dz, -dx),
                        _ => (-dz, dx),
                    };
                    fwd >= z_near && fwd <= z_far && lat.abs() <= fwd * tan_half_x
                });
                if any_vertex_in_face {
                    assert!(hit, "face {face} falsely culled chunk {chunk:?}");
                }
            }
        }
        assert!(face_hits > 0 && face_hits < chunks.len());
        total_face_hits += face_hits;
    }
    assert!(total_face_hits < chunks.len() * 4);
}

#[test]
fn shadow_chunks_update_y_bounds_on_move_ground_vertices_and_apply_cell_heights() {
    let Some((device, queue)) = test_gpu() else {
        return;
    };
    let mut grid = TerrainMesh::create_grid(&device, 48, 48, 1.0, |_, _| 0.0);
    assert!(grid.shadow_chunks().len() >= 9);
    let initial_chunks = grid.shadow_chunks().to_vec();

    let target_idx = 5u32 * 49 + 5;
    let orig_pos = grid.vertices[target_idx as usize].position;
    grid.move_ground_vertices(&queue, &[(target_idx, [orig_pos[0], 22.0, orig_pos[2]])]);
    let raised_chunk = grid
        .shadow_chunks()
        .iter()
        .find(|c| {
            orig_pos[0] >= c.min_x
                && orig_pos[0] <= c.max_x
                && orig_pos[2] >= c.min_z
                && orig_pos[2] <= c.max_z
        })
        .expect("chunk containing moved vertex");
    assert!(raised_chunk.max_y >= 22.0, "max_y={}", raised_chunk.max_y);

    grid.move_ground_vertices(&queue, &[(target_idx, [orig_pos[0], -14.0, orig_pos[2]])]);
    let lowered_chunk = grid
        .shadow_chunks()
        .iter()
        .find(|c| {
            orig_pos[0] >= c.min_x
                && orig_pos[0] <= c.max_x
                && orig_pos[2] >= c.min_z
                && orig_pos[2] <= c.max_z
        })
        .expect("chunk containing lowered vertex");
    assert!(
        lowered_chunk.min_y <= -14.0,
        "min_y={}",
        lowered_chunk.min_y
    );
    assert_eq!(
        grid.shadow_chunks().last().unwrap().max_y,
        initial_chunks.last().unwrap().max_y
    );

    let w = 48usize;
    let mesh = mandrake_view::water::synthetic_mesh(w as u16, w as u16, |_, _| 0);
    let mut terrain = TerrainMesh::from_mesh_tag(&device, &mesh, 1.0, None, None);
    assert!(terrain.shadow_chunks().len() >= 9);
    let sine = [0i16; 1024];
    let raise_cell = 6 * w + 6;
    let drop_cell = 40 * w + 40;
    let upload = terrain.apply_cell_heights(
        &queue,
        &[(raise_cell, 18 * 512, 0), (drop_cell, -12 * 512, 0)],
        &sine,
    );
    assert_eq!(upload.indices, 0, "indices_changed must be false");
    let raised_v = terrain.vertices[6 * (w + 1) + 6].position;
    let dropped_v = terrain.vertices[40 * (w + 1) + 40].position;
    let (r_lo, r_hi) = terrain
        .height_range_in_xz(raised_v[0], raised_v[0], raised_v[2], raised_v[2])
        .expect("raised range");
    assert!(r_hi >= 18.0 && r_lo <= 0.0, "r_lo={r_lo} r_hi={r_hi}");
    let (d_lo, _) = terrain
        .height_range_in_xz(dropped_v[0], dropped_v[0], dropped_v[2], dropped_v[2])
        .expect("dropped range");
    assert!(d_lo <= -12.0, "d_lo={d_lo}");
}

#[test]
fn extend_shadow_bounds_for_lowered_updates_chunk_min_y_and_survives_rebuild() {
    let Some((device, queue)) = test_gpu() else {
        return;
    };
    let (mut mesh, mut lod) = synthetic_water_mesh(32, 32);
    for r in 0..8usize {
        for c in 0..8usize {
            mesh.cells[r * 32 + c].physical_height = -18 * 512;
        }
    }
    for r in 16..32usize {
        for c in 16..32usize {
            mesh.cells[r * 32 + c] = mandrake_tag::mesh::Myth2Cell {
                physical_height: 128,
                flags: 0,
                first_object_index: -1,
                media_height: 0,
                model_index: -1,
                ..Default::default()
            };
        }
    }
    for by in 8..16usize {
        for bx in 8..16usize {
            lod.words[by * 16 + bx] &= (1 << LOD_MEDIA_SHIFT) - 1;
        }
    }
    let mut terrain = TerrainMesh::from_mesh_tag(
        &device,
        &mesh,
        1.0,
        Some(MediaSurface::default()),
        Some(&lod),
    );
    assert!(terrain.shadow_chunks().len() >= 4);

    let river_pos = terrain.vertices[2 * 33 + 2].position;
    let dry_pos = terrain.vertices[31 * 33 + 31].position;
    let (before_lo, before_hi) = terrain
        .height_range_in_xz(river_pos[0], river_pos[0], river_pos[2], river_pos[2])
        .expect("river height range before");
    let (dry_before_lo, _) = terrain
        .height_range_in_xz(dry_pos[0], dry_pos[0], dry_pos[2], dry_pos[2])
        .expect("dry height range before");
    assert!(
        before_lo > -3.0,
        "surface-only chunk min_y should start near media height (-1.0): {before_lo}"
    );

    let lowered = terrain.lowered_vertices(&mesh);
    terrain.extend_shadow_bounds_for_lowered(&lowered);

    let (after_lo, after_hi) = terrain
        .height_range_in_xz(river_pos[0], river_pos[0], river_pos[2], river_pos[2])
        .expect("river height range after");
    assert!(
        after_lo <= -19.0,
        "expected lowered riverbed min_y <= -19.0, got {after_lo}"
    );
    assert_eq!(after_hi, before_hi);

    let (dry_after_lo, _) = terrain
        .height_range_in_xz(dry_pos[0], dry_pos[0], dry_pos[2], dry_pos[2])
        .expect("dry height range after");
    assert_eq!(
        dry_after_lo, dry_before_lo,
        "dry chunk away from river should not be lowered"
    );

    let sine = test_sine_table();
    let mut next_lod = lod.clone();
    make_cell_region_high_lod(&mut next_lod, 0, 0, 7, 7);
    terrain
        .apply_lod_words(&device, &queue, Some(&next_lod), &sine)
        .expect("apply_lod_words");
    let (rebuilt_lo, _) = terrain
        .height_range_in_xz(river_pos[0], river_pos[0], river_pos[2], river_pos[2])
        .expect("river height range after LOD rebuild");
    assert!(
        rebuilt_lo <= -19.0,
        "lowered riverbed min_y must survive rebuild_shadow_chunks: {rebuilt_lo}"
    );
}

#[test]
fn detailed_terrain_move_vertices_updates_grid_and_mean_corners_and_occluders() {
    let Some((device, queue)) = test_gpu() else {
        return;
    };
    let (mesh, lod) = synthetic_water_mesh(8, 8);
    let detail = empty_landscape_detail(8, 8);
    let mut terrain =
        TerrainMesh::from_mesh_tag_detailed(&device, &mesh, 1.0, None, Some(&lod), Some(&detail));
    let sources = terrain
        .vertex_sources
        .as_ref()
        .expect("detailed vertex sources")
        .clone();
    let live_n = terrain.num_indices as usize;

    let mean_entry = (0..live_n)
        .find_map(|e| match sources[e] {
            VertexSource::Mean(a, b) => Some((e, a, b)),
            VertexSource::Grid(_) => None,
        })
        .expect("LOD mesh with unsubdivided blocks should contain Mean corners");
    let (_, target_grid, partner_grid) = mean_entry;
    assert!(
        sources[..live_n].contains(&VertexSource::Grid(target_grid)),
        "target grid vertex must also have direct Grid corners"
    );

    let partner_pos = terrain.grid_positions.as_ref().unwrap()[partner_grid as usize];
    let orig_pos = terrain.grid_positions.as_ref().unwrap()[target_grid as usize];
    let moved_pos = [orig_pos[0] - 0.25, 19.5, orig_pos[2] + 0.25];
    terrain.move_ground_vertices(&queue, &[(target_grid, moved_pos)]);

    for (e, &src) in sources[..live_n].iter().enumerate() {
        match src {
            VertexSource::Grid(g) if g == target_grid => {
                assert_eq!(terrain.vertices[e].position, moved_pos);
            }
            VertexSource::Mean(a, b) if a == target_grid && b == partner_grid => {
                let expected = [
                    (moved_pos[0] + partner_pos[0]) * 0.5,
                    (moved_pos[1] + partner_pos[1]) * 0.5,
                    (moved_pos[2] + partner_pos[2]) * 0.5,
                ];
                assert_eq!(terrain.vertices[e].position, expected);
            }
            VertexSource::Mean(a, b) if b == target_grid && a == partner_grid => {
                let expected = [
                    (partner_pos[0] + moved_pos[0]) * 0.5,
                    (partner_pos[1] + moved_pos[1]) * 0.5,
                    (partner_pos[2] + moved_pos[2]) * 0.5,
                ];
                assert_eq!(terrain.vertices[e].position, expected);
            }
            _ => {}
        }
    }

    let gpu_bytes = readback_vertex_buffer(&device, &queue, &terrain);
    let cpu_bytes: &[u8] = bytemuck::cast_slice(terrain.cpu_buffers().0);
    assert_eq!(gpu_bytes, cpu_bytes);

    let (lo, hi) = terrain
        .height_range_in_xz(moved_pos[0], moved_pos[0], moved_pos[2], moved_pos[2])
        .expect("shadow chunk range after move_ground_vertices");
    assert!(hi >= 19.5 && lo <= 0.0, "lo={lo} hi={hi}");

    let mut tfl_mesh = mesh.clone();
    tfl_mesh.submesh_w = 1;
    tfl_mesh.submesh_h = 1;
    tfl_mesh.cell_width = 16;
    tfl_mesh.cell_height = 16;
    tfl_mesh.total_cells = 16 * 16;
    tfl_mesh.cells = vec![mandrake_tag::mesh::Myth2Cell::default(); 16 * 16];
    let tfl_detail = empty_landscape_detail(16, 16);
    let mut tfl_terrain =
        TerrainMesh::from_tfl_detailed(&device, &tfl_mesh, 2.0, &tfl_detail, |c, r| {
            (!(c == 0 && r == 0), c == 1 && r == 0)
        });
    assert!(tfl_terrain.detail_buffer.is_some());
    assert!(!tfl_terrain.is_plain_grid());
    assert_eq!(tfl_terrain.num_media_indices, 6);
    assert_eq!(tfl_terrain.num_indices, (16 * 16 - 1) * 6);
    assert_eq!(
        tfl_terrain.num_occluder_vertices,
        tfl_terrain.num_indices - tfl_terrain.num_media_indices
    );
    assert_eq!(
        tfl_terrain.drawn_indices().map(<[u32]>::len),
        Some(tfl_terrain.num_indices as usize)
    );

    let wave_grid = 2u32 * 17 + 2;
    let wave_pos = [11.75, 0.5, -12.25];
    tfl_terrain.move_vertices(&queue, &[(wave_grid, wave_pos)]);
    let tfl_sources = tfl_terrain.vertex_sources.as_ref().unwrap();
    let mut hit_count = 0usize;
    for (e, &src) in tfl_sources.iter().enumerate() {
        if src == VertexSource::Grid(wave_grid) {
            assert_eq!(tfl_terrain.vertices[e].position, wave_pos);
            hit_count += 1;
        }
    }
    assert!(hit_count > 0);
    let tfl_gpu = readback_vertex_buffer(&device, &queue, &tfl_terrain);
    let tfl_cpu: &[u8] = bytemuck::cast_slice(tfl_terrain.cpu_buffers().0);
    assert_eq!(tfl_gpu, tfl_cpu);
}
