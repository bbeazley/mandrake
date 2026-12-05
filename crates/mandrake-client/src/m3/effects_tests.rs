#[cfg(feature = "slow-tests")]
use mandrake_m3_render::LpgrGroupState;
#[cfg(feature = "slow-tests")]
use mandrake_m3_render::lpgr::LPGR_FLAG_HAS_FADE_OUT;
#[cfg(feature = "slow-tests")]
use mandrake_tag::m3::{GrspTag, SpriTag, open_m3_tags};

use super::super::effects::*;
use super::super::skmd::m3_fixed_to_world;
#[cfg(feature = "slow-tests")]
use super::dynamic::*;
use super::grsp::*;
use super::projectiles::*;
use super::weather::*;

#[test]
fn lpgr_water_extinguish_is_permanent_and_respects_flags() {
    let mut cells = Vec::new();
    for _row in 0..4 {
        for col in 0..4 {
            let is_water = col >= 2;
            cells.push(mandrake_tag::mesh::Myth2Cell {
                physical_height: if is_water { 0 } else { 512 },
                media_height: if is_water { 512 } else { 0 },
                flags: if is_water { 0x0800 } else { 0 },
                ..Default::default()
            });
        }
    }
    let mesh = mandrake_tag::mesh::MeshTag {
        mesh_id: FourCC(*b"test"),
        landscape_tag: FourCC([0; 4]),
        media_tag: FourCC([0; 4]),
        submesh_w: 1,
        submesh_h: 1,
        cell_width: 4,
        cell_height: 4,
        total_cells: 16,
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

    let torch_chain = LpgrChainInfo {
        sprites: Vec::new(),
        lights: vec![LpgrChainLight {
            sprite_idx: Some(0),
            loli_tag: FourCC(*b"02tl"),
            z_offset: -31.0 / 512.0,
            lifespan_ticks: 0,
        }],
        z_offset: -31.0 / 512.0,
        dies_below_surface: true,
        dies_when_empty: true,
    };
    let mut extinguished = std::collections::HashSet::new();
    let owner = DynamicEffectOwner::Monster(42);
    let tag = FourCC(*b"02tf");

    let dry_pos = m3_fixed_to_world(&mesh, 256, 768, 768);
    assert!(
        !lpgr_is_extinguished(
            &mesh,
            &mut extinguished,
            owner,
            tag,
            0,
            dry_pos,
            &torch_chain
        ),
        "torch held above dry ground must stay lit"
    );
    assert!(extinguished.is_empty());

    let wet_pos = m3_fixed_to_world(&mesh, 3 * 512, 768, 400);
    assert!(
        lpgr_is_extinguished(
            &mesh,
            &mut extinguished,
            owner,
            tag,
            0,
            wet_pos,
            &torch_chain
        ),
        "torch dipping below water surface must extinguish"
    );
    assert!(extinguished.contains(&(owner, tag, 0)));

    assert!(
        lpgr_is_extinguished(
            &mesh,
            &mut extinguished,
            owner,
            tag,
            0,
            dry_pos,
            &torch_chain
        ),
        "extinguished torch must stay permanently out after returning to dry land"
    );

    let non_extinguishing = LpgrChainInfo {
        dies_below_surface: false,
        dies_when_empty: false,
        ..torch_chain
    };
    assert!(
        !lpgr_is_extinguished(
            &mesh,
            &mut extinguished,
            DynamicEffectOwner::Monster(99),
            tag,
            0,
            wet_pos,
            &non_extinguishing
        ),
        "lpgr without dies_below_surface must remain lit"
    );
}

#[test]
fn grsp_keyframe_sampling_interpolates_color_and_scale() {
    let colors = [[0.15, 0.25, 0.0, 0.0], [0.0, 0.25, 0.1, 0.0]];
    let scales = [0.75, 1.25];

    let (c0, s0) = sample_grsp_keyframe(&colors, &scales, 0.0);
    assert_eq!(c0, [0.15, 0.25, 0.0, 0.0]);
    assert!((s0 - 0.75).abs() < 1e-5);

    let (cmid, smid) = sample_grsp_keyframe(&colors, &scales, 0.25);
    assert!((cmid[0] - 0.075).abs() < 1e-5);
    assert!((cmid[1] - 0.25).abs() < 1e-5);
    assert!((cmid[2] - 0.05).abs() < 1e-5);
    assert_eq!(cmid[3], 0.0);
    assert!((smid - 1.0).abs() < 1e-5);

    let (def_c, def_s) = sample_grsp_keyframe(&[], &[], 0.5);
    assert_eq!(def_c, [1.0; 4]);
    assert_eq!(def_s, 1.0);
}

#[test]
fn weather_density_and_count_apply_mult_and_clock() {
    assert_eq!(effective_weather_density(None, 0x100), 0xffff);
    assert_eq!(effective_weather_density(Some(0x8000), 0x100), 0x8000);
    assert_eq!(effective_weather_density(None, 0x080), 0x7fff);
    assert_eq!(effective_weather_density(None, 0), 0);
    assert_eq!(effective_weather_density(Some(0x8000), 0x200), 0xffff);

    assert_eq!(target_weather_count(600, 0xffff), 599);
    assert_eq!(target_weather_count(600, 0x8000), 300);
    assert_eq!(target_weather_count(600, 0), 0);
}

#[test]
fn cell_has_open_water_requires_media_flags_and_surface_above_terrain() {
    let mut cell = mandrake_tag::Myth2Cell {
        physical_height: -1248,
        media_height: -1152,
        flags: 0x0066,
        ..Default::default()
    };
    assert!(!cell_has_open_water(&cell));

    cell.flags = 0x0800;
    assert!(cell_has_open_water(&cell));

    cell.flags = 0x1000;
    assert!(cell_has_open_water(&cell));

    cell.flags = 0x3800;
    assert!(cell_has_open_water(&cell));

    cell.flags = 0x4800;
    assert!(!cell_has_open_water(&cell));

    cell.flags = 0x3800;
    cell.media_height = cell.physical_height;
    assert!(!cell_has_open_water(&cell));
}

#[test]
fn weather_spatial_density_matches_engine_gradient() {
    let retail_02ra = [256, 13, 256, 256];
    let west = effective_weather_density_at(Some(0xffff), 0x100, retail_02ra, (256, 192), (16, 64));
    let east_cave =
        effective_weather_density_at(Some(0xffff), 0x100, retail_02ra, (256, 192), (220, 100));
    assert!(west > 58_000, "expected heavy marsh rain, got {west}");
    assert!(
        east_cave < 16_000,
        "expected strong east attenuation, got {east_cave}"
    );

    let half_y = [256, 256, 128, 128];
    let half = effective_weather_density_at(Some(0xffff), 0x100, half_y, (256, 192), (128, 96));
    assert_eq!(half, 0x7fff);

    let stopped =
        effective_weather_density_at(Some(0), 0x100, [256, 256, 256, 256], (256, 192), (20, 64));
    assert_eq!(stopped, 0);
}

#[test]
fn spri_contrail_sampling_honors_keyframe_durations_and_timed_life() {
    let variant = ProjectileSpriVariant {
        img_idx: 0,
        base_size: [0.3, 0.3],
        layer_img_indices: vec![0, 0, 0],
        layer_base_sizes: vec![[0.3, 0.3]; 3],
        layer_anchors: vec![[0.5, 0.5]; 3],
        colors: vec![
            [1.0, 1.0, 1.0, 0.0],
            [1.0, 0.5, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
        ],
        scales: vec![0.0, 1.0, 0.0],
        rotations_rad: vec![0.0; 3],
        durations: vec![4, 6, 10],
        lifetime_ticks: 20,
        loop_count: 8,
        one_shot: false,
        timed_life: true,
    };
    let (kf0, next0, f0) = sample_spri_variant_at_ticks(&variant, 2.0, true).expect("alive");
    assert_eq!((kf0, next0), (0, 1));
    assert!((f0 - 0.5).abs() < 1e-4);

    let (kf1, next1, f1) = sample_spri_variant_at_ticks(&variant, 7.0, true).expect("alive");
    assert_eq!((kf1, next1), (1, 2));
    assert!((f1 - 0.5).abs() < 1e-4);

    assert!(
        sample_spri_variant_at_ticks(&variant, 8.0, true).is_none(),
        "timed_life contrail must expire at loop_count ticks"
    );
}

#[cfg(feature = "slow-tests")]
#[test]
fn grsp_weather_rain_and_static_lpgr_propagate_multi_layer_and_multi_shard_dispatch() {
    let Ok((device, queue)) = pollster::block_on(crate::headless_render::headless_device(
        "M3 Multi-Shard Atlas Dispatch Check",
    )) else {
        return;
    };
    let config = mandrake_render::RenderPipelineConfig {
        target_format: wgpu::TextureFormat::Rgba8Unorm,
        ..Default::default()
    };
    let mut billboard_renderer = BillboardRenderer::new(&device, &queue, &config);

    let make_two_shard_atlas = |layout: &wgpu::BindGroupLayout| -> TextureAtlas {
        let images = vec![
            image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255])),
            image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255])),
        ];
        let offsets = vec![(2, 2), (2, 2)];
        let mut atlas =
            create_atlas_from_images_with_offsets(&device, &queue, layout, &images, &offsets);
        let second_shard = create_atlas_from_images_with_offsets(
            &device,
            &queue,
            layout,
            &images[1..],
            &offsets[1..],
        )
        .shards
        .remove(0);
        atlas.shards.push(second_shard);
        atlas.frames[0].layer = 2;
        atlas.frames[0].shard = 0;
        atlas.frames[1].layer = 5;
        atlas.frames[1].shard = 1;
        atlas
    };

    let mut raw_mesh = vec![0u8; mandrake_tag::m3::M3MeshTag::HEADER_SIZE + 1024 * 32];
    raw_mesh[0x08..0x0a].copy_from_slice(&1u16.to_be_bytes());
    raw_mesh[0x0a..0x0c].copy_from_slice(&1u16.to_be_bytes());
    raw_mesh[0x18..0x1c]
        .copy_from_slice(&(mandrake_tag::m3::M3MeshTag::HEADER_SIZE as u32).to_be_bytes());
    raw_mesh[0x1c..0x20].copy_from_slice(&((1024 * 32) as u32).to_be_bytes());
    let mut mesh = mandrake_tag::m3::M3MeshTag::from_bytes(&raw_mesh)
        .expect("synthetic mesh")
        .mesh;
    mesh.cell_width = 16;
    mesh.cell_height = 16;
    mesh.cells = vec![mandrake_tag::mesh::Myth2Cell::default(); 16 * 16];

    let mut grsp = M3GrspSystem {
        atlas: make_two_shard_atlas(&billboard_renderer.texture_bind_group_layout),
        slots: vec![
            M3GrspSlotData {
                img_idx: 0,
                base_w: 0.4,
                base_h: 0.5,
                anchor: [0.5, 1.0],
                density: 0x100,
                mask_w: 4,
                mask_h: 4,
                mask_pixels: vec![255; 16],
                colors: vec![[1.0, 1.0, 1.0, 0.0]],
                scales: vec![1.0],
            },
            M3GrspSlotData {
                img_idx: 1,
                base_w: 0.4,
                base_h: 0.5,
                anchor: [0.5, 1.0],
                density: 0x100,
                mask_w: 4,
                mask_h: 4,
                mask_pixels: vec![255; 16],
                colors: vec![[1.0, 1.0, 1.0, 0.0]],
                scales: vec![1.0],
            },
        ],
        last_chunk: None,
        instances_buf: DynamicBillboardBuffer::default(),
        scratch_instances: Vec::new(),
    };
    grsp.update(&device, &queue, &mut billboard_renderer, &mesh, [0.0; 3]);
    assert!(
        grsp.scratch_instances
            .iter()
            .any(|b| b.layer() == 2 && b.atlas_shard() == 0),
        "GRSP slot 0 must retain layer 2 and shard 0"
    );
    assert!(
        grsp.scratch_instances
            .iter()
            .any(|b| b.layer() == 5 && b.atlas_shard() == 1),
        "GRSP slot 1 must retain layer 5 and shard 1"
    );
    let expected_base_flags = M3_BILLBOARD_FLAG_CYLINDRICAL | M3_BILLBOARD_FLAG_PREMULT_ADDITIVE;
    assert!(grsp.scratch_instances.iter().all(|b| {
        (b.flags & !mandrake_view::billboard::BILLBOARD_ATLAS_SHARD_MASK) == expected_base_flags
    }));
    let (_, grsp_count) = grsp.instances_buf.as_slice().expect("grsp buffer");
    let mut grsp_shards = Vec::new();
    let mut grsp_total = 0u32;
    crate::render_passes::SpriteAtlases {
        atlas: &grsp.atlas,
        team: None,
    }
    .for_each_run(&grsp.scratch_instances, 0..grsp_count, |bg, range| {
        let shard = if bg == grsp.atlas.shard_bind_group(0) {
            0u32
        } else if bg == grsp.atlas.shard_bind_group(1) {
            1u32
        } else {
            panic!("unexpected bind group");
        };
        grsp_shards.push(shard);
        grsp_total += range.len() as u32;
    });
    assert_eq!(grsp_total, grsp_count);
    assert!(grsp_shards.contains(&0) && grsp_shards.contains(&1));

    let rain_spri = CachedSpri {
        def: mandrake_m3_render::SpriDef {
            layers: vec![
                mandrake_m3_render::SpriLayerDef {
                    base_size: [0.1, 0.2],
                    anchor: [0.5, 0.5],
                    texture_stack: None,
                    stack_index: 0,
                    texture_index: 0,
                },
                mandrake_m3_render::SpriLayerDef {
                    base_size: [0.1, 0.2],
                    anchor: [0.5, 0.5],
                    texture_stack: None,
                    stack_index: 0,
                    texture_index: 1,
                },
            ],
            anims: vec![mandrake_m3_render::SpriAnimDef {
                weight: 1,
                loop_count: 0,
                flags: 0,
                layer_indices: vec![0, 1],
                durations: vec![4, 4],
                colors: vec![[1.0; 4], [1.0; 4]],
                rotations_rad: vec![0.0, 0.0],
                scales: vec![1.0, 1.0],
            }],
            total_weight: 1,
        },
        layer_frames: vec![Some(0), Some(1)],
    };
    let mut rain = M3WeatherRain {
        atlas: make_two_shard_atlas(&billboard_renderer.texture_bind_group_layout),
        def: crate::particles::ParticleDefinition {
            flags: 0,
            collection_reference: FourCC(*b"rain"),
            min_depth: 0,
            fade_start: 100 * 512,
            fade_end: 200 * 512,
            sequence: 0,
            count: 64,
            scale: 256,
            ambient_sound: None,
            splash_group: None,
            splash_tries: 0,
            splash_period: 1,
            velocity: [0, 0, -65536],
            velocity_range: [0, 0, 0],
            grid: 32,
            top: 10 * 512,
            floor: -2 * 512,
            cell_shift: 9,
            first_bitmap: false,
        },
        spatial_density: [0x100; 4],
        spri_total_dur: weather_spri_total_dur(&rain_spri),
        spri: rain_spri,
        splash: None,
        particle_seeds: (0..64).map(WeatherParticleSeed::from_index).collect(),
        instances_buf: DynamicBillboardBuffer::default(),
        scratch_instances: Vec::new(),
        last_update_key: None,
        upload_count: 0,
    };
    let mut snap = super::super::test_support::test_snapshot(Vec::new());
    snap.particle_clock_density = Some(0xffff);
    snap.particle_density_mult = 0x100;
    rain.update(
        &device,
        &queue,
        &mut billboard_renderer,
        &mesh,
        [0.0, 8.0, -10.0],
        [0.0, 0.0, 0.0],
        12,
        0.0,
        Some(&snap),
    );
    assert!(
        rain.scratch_instances
            .iter()
            .any(|b| b.layer() == 2 && b.atlas_shard() == 0),
        "weather rain frame 0 must retain layer 2 and shard 0"
    );
    assert!(
        rain.scratch_instances
            .iter()
            .any(|b| b.layer() == 5 && b.atlas_shard() == 1),
        "weather rain frame 1 must retain layer 5 and shard 1"
    );
    assert!(rain.scratch_instances.iter().all(|b| {
        (b.flags & !mandrake_view::billboard::BILLBOARD_ATLAS_SHARD_MASK)
            == M3_BILLBOARD_FLAG_PREMULT_ADDITIVE
    }));
    let (_, rain_count) = rain.instances_buf.as_slice().expect("rain buffer");
    let mut rain_shards = Vec::new();
    let mut rain_total = 0u32;
    crate::render_passes::SpriteAtlases {
        atlas: &rain.atlas,
        team: None,
    }
    .for_each_run(&rain.scratch_instances, 0..rain_count, |bg, range| {
        let shard = if bg == rain.atlas.shard_bind_group(0) {
            0u32
        } else if bg == rain.atlas.shard_bind_group(1) {
            1u32
        } else {
            panic!("unexpected bind group");
        };
        rain_shards.push(shard);
        rain_total += range.len() as u32;
    });
    assert_eq!(rain_total, rain_count);
    assert!(rain_shards.contains(&0) && rain_shards.contains(&1));

    assert_eq!(rain.upload_count, 1);
    rain.update(
        &device,
        &queue,
        &mut billboard_renderer,
        &mesh,
        [0.0, 8.0, -10.0],
        [0.0, 0.0, 0.0],
        12,
        0.0,
        Some(&snap),
    );
    assert_eq!(
        rain.upload_count, 1,
        "paused weather rain with unchanged camera/tick must skip GPU upload"
    );
    rain.update(
        &device,
        &queue,
        &mut billboard_renderer,
        &mesh,
        [1.0, 8.0, -10.0],
        [0.0, 0.0, 0.0],
        12,
        0.0,
        Some(&snap),
    );
    assert_eq!(rain.upload_count, 2);
}
