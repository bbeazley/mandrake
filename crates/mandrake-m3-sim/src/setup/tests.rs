use super::spawning::jitter_movement_speed;
use super::*;

#[test]
fn movement_speed_jitter_threshold_and_range() {
    let mut rng = M3Rng::with_recording(0x1234_5678, true);
    assert_eq!(jitter_movement_speed(36, &mut rng), 36);
    assert_eq!(rng.log.len(), 0);

    let jittered = jitter_movement_speed(40, &mut rng);
    assert_eq!(rng.log.len(), 1);
    assert_eq!(rng.log[0].site, SITE_MONSTER_SPEED_JITTER);
    assert!((39..=40).contains(&jittered));
}

#[test]
fn object_grid_and_datum_ids_invariants_across_mutations() {
    let mut datum_ids = DatumIds::default();
    let mut objects: Vec<M3Object> = Vec::new();
    datum_ids.rebuild_indexes(8, 8, &objects);
    assert!(datum_ids.verify_invariants(&objects).is_ok());

    let make_obj = |x: i32, y: i32, owner_type: u8, cell_order: u32| M3Object {
        identifier: 0,
        x,
        y,
        z: 0,
        vx: 0,
        vy: 0,
        vz: 0,
        height_above_mesh: 0,
        hover_height: 0,
        facing: 0,
        pitch: 0,
        roll: 0,
        scale: 0x100,
        vitality: 100,
        max_vitality: 100,
        radius: 0x100,
        col_radius: 0x100,
        min_z: 0,
        max_z: 0x200,
        object_tag: None,
        skmd_tag: None,
        is_skeletal: false,
        owner_type,
        owner_index: None,
        owner_object: None,
        attached_object: None,
        fade_counter: 0,
        dormant_proj_tag: None,
        dormant_visual_owner: None,
        active_proj_tag: None,
        scenery_tag: None,
        scenery_impassable: false,
        animating_scenery: false,
        sway: false,
        skmd_part: 0,
        attached_skmd_parts: AttachedSkmdParts::new(),
        attached_skmds: Vec::new(),
        txst_perm: 0,
        flags: 0,
        activation_flags: 0,
        current_state: -1,
        current_anim: None,
        current_frame: -1,
        prev_anim: None,
        prev_frame: -1,
        anim_speed: 0x10000,
        anim_accum: 0,
        blend_weight: 0.0,
        blend_duration: 0.1,
        anim_just_changed: false,
        anim_finished: false,
        anim_origin: [x, y, 0],
        anim_prev_facing: 0,
        cell_order,
        generation: 1,
        skelmodel_id: 0,
        artifact_charges: -1,
    };

    let i0 = datum_ids.alloc_object_slot_fast(&mut objects, make_obj(2 << 9, 3 << 9, 2, 10));
    let i1 = datum_ids.alloc_object_slot_fast(&mut objects, make_obj(2 << 9, 3 << 9, 4, 20));
    let i2 = datum_ids.alloc_object_slot_fast(&mut objects, make_obj(-100, 3 << 9, 2, 30));
    assert!(datum_ids.verify_invariants(&objects).is_ok());
    assert_eq!(
        datum_ids.object_grid.iter_cell(2, 3).collect::<Vec<_>>(),
        vec![i1, i0]
    );
    assert_eq!(datum_ids.object_grid.oob_objects(), &[i2]);
    assert_eq!(datum_ids.dormant_proj_indices, vec![i1]);

    objects[i0].x = 5 << 9;
    objects[i0].y = 6 << 9;
    objects[i0].cell_order = datum_ids.alloc_cell_order() + 100;
    datum_ids.object_grid.update_object(&objects, i0);
    assert!(datum_ids.verify_invariants(&objects).is_ok());

    objects[i2].x = 5 << 9;
    objects[i2].y = 6 << 9;
    datum_ids.object_grid.update_object(&objects, i2);
    assert!(datum_ids.verify_invariants(&objects).is_ok());
    assert_eq!(
        datum_ids.object_grid.iter_cell(5, 6).collect::<Vec<_>>(),
        vec![i0, i2]
    );

    datum_ids.set_object_identifier_fast(&mut objects, i0, 1234);
    assert_eq!(datum_ids.object_id_to_index.get(&1234), Some(&i0));
    assert!(datum_ids.verify_invariants(&objects).is_ok());

    datum_ids.delete_object_slot_fast(&mut objects, i1);
    assert!(datum_ids.dormant_proj_indices.is_empty());
    assert!(datum_ids.verify_invariants(&objects).is_ok());

    let i1_reused =
        datum_ids.alloc_object_slot_fast(&mut objects, make_obj(2 << 9, 3 << 9, 4, 200));
    assert_eq!(i1_reused, i1);
    assert!(datum_ids.verify_invariants(&objects).is_ok());

    objects[i0].x = 7 << 9;
    assert!(datum_ids.verify_invariants(&objects).is_err());
    datum_ids.object_grid.update_object(&objects, i0);
    assert!(datum_ids.verify_invariants(&objects).is_ok());
}

fn synthetic_scenery_palette(tag_id: FourCC, team: i16, game_type_mask: u32) -> MarkerPaletteEntry {
    let mut user_data = [0u8; 24];
    user_data[0..2].copy_from_slice(&team.to_be_bytes());
    user_data[4..8].copy_from_slice(&game_type_mask.to_be_bytes());
    MarkerPaletteEntry {
        marker_type: MARKER_TYPE_SCENERY,
        flags: 0,
        tag_id,
        user_data,
    }
}

fn synthetic_scenery_marker(
    palette_index: i16,
    marker_id: i16,
    cell_x: i32,
    cell_y: i32,
) -> MarkerEntry {
    MarkerEntry {
        flags: 0,
        marker_type: MARKER_TYPE_SCENERY,
        palette_index,
        marker_id,
        difficulty_flags: 0,
        x: (cell_x << 9) + 256,
        y: (cell_y << 9) + 256,
        z: 0,
        yaw: 0,
        pitch: 0,
        roll: 0,
        type_data: [0; 32],
    }
}

fn synthetic_m3_data(
    mode: i16,
    game_type: i16,
    players: Vec<mandrake_rec::m3::M3PlayerInfo>,
) -> M3Data {
    let mut raw_mesh = vec![0u8; mandrake_tag::m3::M3MeshTag::HEADER_SIZE + 32 * 32 * 32];
    raw_mesh[0x08..0x0a].copy_from_slice(&1u16.to_be_bytes());
    raw_mesh[0x0a..0x0c].copy_from_slice(&1u16.to_be_bytes());
    raw_mesh[0x18..0x1c]
        .copy_from_slice(&(mandrake_tag::m3::M3MeshTag::HEADER_SIZE as u32).to_be_bytes());
    raw_mesh[0x1c..0x20].copy_from_slice(&((32 * 32 * 32) as u32).to_be_bytes());
    raw_mesh[0x54..0x58].copy_from_slice(&2i32.to_be_bytes());
    let mesh_id = FourCC::new(*b"test");
    let archive = mandrake_tag::TagArchive::from_monolith_tags(
        "synthetic",
        vec![mandrake_tag::archive_writer::MonolithTag {
            header: mandrake_tag::header::SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: mandrake_tag::header::encode_c_string("test mesh"),
                tag_type: FourCC::new(*b"mesh"),
                tag_id: mesh_id,
                tag_data_offset: 0,
                tag_data_size: 0,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: mandrake_tag::header::SBTagHeader::SIGNATURE,
            },
            data: raw_mesh,
        }],
    )
    .expect("synthetic archive");
    let film = mandrake_rec::m3::M3Recording {
        header: mandrake_rec::m3::M3RecordingHeader {
            name: String::new(),
            tag_type: mandrake_rec::m3::M3RecordingHeader::TAG_TYPE,
            tag_id: mesh_id,
            version: 3,
            sub_version: 0,
            commands_offset: mandrake_rec::m3::M3RecordingHeader::FIXED_HEADER_SIZE as u32,
            end_tick: 100,
            mode,
            game_type,
            game_options_flags: 0,
            time_limit: 0,
            mesh_tag_id: mesh_id,
            difficulty: 2,
            max_players: 16,
            team_size: -1,
            initial_seed: 1,
            planning_time: 0,
            local_player: 0,
            timestamp: String::new(),
            active_plugins: Vec::new(),
            players,
            thumbnail: None,
            monster_initializers: Vec::new(),
        },
        tick_commands: Vec::new(),
    };
    M3Data::load_from_archive(&archive, film).expect("load synthetic m3 data")
}

#[test]
fn non_network_modes_spawn_and_delete_netgame_flag_scenery() {
    for (mode, game_type) in [(2i16, 13i16), (3i16, 0i16)] {
        let mut data = synthetic_m3_data(mode, game_type, crate::data::default_solo_players());
        let flag_scen = FourCC::new(*b"flgs");
        let flag_obj = FourCC::new(*b"flgo");
        let tree_scen = FourCC::new(*b"tree");
        let tree_obj = FourCC::new(*b"treo");

        data.object_defs.insert(
            flag_obj,
            crate::data::ObjectDef {
                scale: 0x100,
                scale_range: 0x20,
                radius: 0x180,
                ..Default::default()
            },
        );
        data.object_defs.insert(
            tree_obj,
            crate::data::ObjectDef {
                scale: 0x100,
                scale_range: 0,
                radius: 0x180,
                ..Default::default()
            },
        );
        data.scenery_defs.insert(
            flag_scen,
            mandrake_tag::m3::M3SceneryTag {
                flags: SCENERY_FLAG_RANDOM_FACING | 0x8 | 0x80,
                sound_or_core_tag: None,
                object_tag: Some(flag_obj),
                destroyed_projectile_group: None,
                sequence_index: -1,
                destroyed_sequence_index: -1,
                intact_skmd: None,
                destroyed_skmd: None,
            },
        );
        data.scenery_netgame_flag.insert(flag_scen, (0, 1));
        data.scenery_defs.insert(
            tree_scen,
            mandrake_tag::m3::M3SceneryTag {
                flags: 0x80,
                sound_or_core_tag: None,
                object_tag: Some(tree_obj),
                destroyed_projectile_group: None,
                sequence_index: -1,
                destroyed_sequence_index: -1,
                intact_skmd: None,
                destroyed_skmd: None,
            },
        );

        data.mesh
            .mesh
            .palettes
            .push(synthetic_scenery_palette(flag_scen, 0, u32::MAX));
        data.mesh
            .mesh
            .palettes
            .push(synthetic_scenery_palette(tree_scen, -1, u32::MAX));
        data.mesh
            .mesh
            .markers
            .push(synthetic_scenery_marker(0, 10, 4, 5));
        data.mesh
            .mesh
            .markers
            .push(synthetic_scenery_marker(1, 20, 10, 11));

        let mut rng = M3Rng::with_recording(0x4242_4242, true);
        let res = set_up_map(&mut data, &mut rng);

        let sites: Vec<u32> = rng.log.iter().map(|d| d.site).collect();
        assert_eq!(sites, vec![SITE_SCENERY_SCALE, SITE_SCENERY_FACING]);
        assert!(res.mp_state.flags.records.is_empty());
        assert_eq!(res.objects.len(), 1);
        assert_eq!(res.objects[0].scenery_tag, Some(tree_scen));
        assert_eq!(res.objects[0].identifier, 20i16.wrapping_add(0x20f5));
        assert_eq!(res.objects[0].generation, 3);
        assert_eq!(data.mesh.mesh.cells[5 * 32 + 4].flags & 0x00ff, 0);
        assert_eq!(data.mesh.mesh.cells[11 * 32 + 10].flags & 0x00ff, 0x00ee);
        assert!(res.datum_ids.verify_invariants(&res.objects).is_ok());
    }
}

#[test]
fn network_scenery_filters_game_type_mask_and_flag_teams() {
    let players = vec![
        mandrake_rec::m3::M3PlayerInfo {
            slot: 0,
            team: 0,
            field_02: 0,
            flags: 0,
            captain: -1,
            net_id: 1,
            name: "Alpha".to_owned(),
            team_name: String::new(),
            primary_color: [0; 3],
            secondary_color: [0; 3],
        },
        mandrake_rec::m3::M3PlayerInfo {
            slot: 1,
            team: 1,
            field_02: 0,
            flags: 0,
            captain: -1,
            net_id: 2,
            name: "Bravo".to_owned(),
            team_name: String::new(),
            primary_color: [0; 3],
            secondary_color: [0; 3],
        },
    ];
    let mut data = synthetic_m3_data(1, 5, players);
    let ctf_mask = 1u32 << 5;
    let bc_mask = 1u32 << 0;

    let prop_scen = FourCC::new(*b"prop");
    let ctf_scen = FourCC::new(*b"ctff");
    let koth_scen = FourCC::new(*b"koth");
    let obj_tag = FourCC::new(*b"obje");

    data.object_defs.insert(
        obj_tag,
        crate::data::ObjectDef {
            scale: 0x100,
            scale_range: 0,
            radius: 0x180,
            ..Default::default()
        },
    );
    for scen_id in [prop_scen, ctf_scen, koth_scen] {
        let is_flag = scen_id != prop_scen;
        data.scenery_defs.insert(
            scen_id,
            mandrake_tag::m3::M3SceneryTag {
                flags: SCENERY_FLAG_RANDOM_FACING | 0x80 | if is_flag { 0x8 } else { 0 },
                sound_or_core_tag: None,
                object_tag: Some(obj_tag),
                destroyed_projectile_group: None,
                sequence_index: -1,
                destroyed_sequence_index: -1,
                intact_skmd: None,
                destroyed_skmd: None,
            },
        );
    }
    data.scenery_netgame_flag.insert(ctf_scen, (5, 0));
    data.scenery_netgame_flag.insert(koth_scen, (9, 0));

    data.mesh.mesh.palettes.extend([
        synthetic_scenery_palette(prop_scen, -1, bc_mask),
        synthetic_scenery_palette(ctf_scen, 0, bc_mask),
        synthetic_scenery_palette(ctf_scen, -1, ctf_mask),
        synthetic_scenery_palette(ctf_scen, 0, ctf_mask),
        synthetic_scenery_palette(ctf_scen, 1, ctf_mask),
        synthetic_scenery_palette(ctf_scen, 2, ctf_mask),
        synthetic_scenery_palette(koth_scen, 0, ctf_mask),
    ]);
    data.mesh.mesh.markers.extend([
        synthetic_scenery_marker(0, 1, 2, 2),
        synthetic_scenery_marker(1, 2, 4, 2),
        synthetic_scenery_marker(2, 3, 6, 2),
        synthetic_scenery_marker(3, 4, 8, 2),
        synthetic_scenery_marker(4, 5, 10, 2),
        synthetic_scenery_marker(5, 6, 12, 2),
        synthetic_scenery_marker(6, 7, 14, 2),
    ]);

    let mut rng = M3Rng::with_recording(0x9999_1111, true);
    let res = set_up_map(&mut data, &mut rng);

    let sites: Vec<u32> = rng.log.iter().map(|d| d.site).collect();
    assert_eq!(sites, vec![SITE_SCENERY_FACING; 5]);

    let registered_teams: Vec<i16> = res.mp_state.flags.records.iter().map(|r| r.team).collect();
    assert_eq!(registered_teams, vec![-1, 0, 1]);

    let live_ids: Vec<i16> = res
        .objects
        .iter()
        .filter(|o| o.identifier != 0)
        .map(|o| o.identifier)
        .collect();
    assert_eq!(
        live_ids,
        vec![
            3i16.wrapping_add(0x20f5),
            4i16.wrapping_add(0x20f5),
            5i16.wrapping_add(0x20f5),
        ]
    );
    for kept_cx in [6usize, 8, 10] {
        assert_eq!(
            data.mesh.mesh.cells[2 * 32 + kept_cx].flags & 0x00ff,
            0x00ee
        );
    }
    for skipped_or_deleted_cx in [2usize, 4, 12, 14] {
        assert_eq!(
            data.mesh.mesh.cells[2 * 32 + skipped_or_deleted_cx].flags & 0x00ff,
            0
        );
    }
    assert!(res.datum_ids.verify_invariants(&res.objects).is_ok());
}

#[test]
fn particle_clock_current_density_transition_pin_and_weather_dud_multiplier() {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |v: u16| {
        for b in v.to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for &(start, target) in &[(0x1000u16, 0xd000u16), (0xe000, 0x0800), (0x4000, 0x4000)] {
        for dur in [1i16, 7, 30, 127, 300] {
            for clock in 0..=i32::from(dur) {
                let state = ParticleClockState {
                    phase: 0,
                    clock,
                    transitioning: true,
                    transition_duration: dur,
                    start_density: start,
                    target_density: target,
                };
                let d = state.current_density();
                let lo = start.min(target);
                let hi = start.max(target);
                assert!(
                    (lo..=hi).contains(&d),
                    "density {d:#x} outside [{lo:#x}, {hi:#x}] at clock={clock}/{dur}"
                );
                mix(d);
            }
        }
    }
    let rising_start = ParticleClockState {
        phase: 0,
        clock: 100,
        transitioning: true,
        transition_duration: 100,
        start_density: 0x1000,
        target_density: 0x9000,
    };
    let rising_mid = ParticleClockState {
        clock: 50,
        ..rising_start
    };
    let rising_end = ParticleClockState {
        clock: 0,
        ..rising_start
    };
    assert_eq!(rising_start.current_density(), 0x1000);
    assert!((0x4ffe..=0x5002).contains(&rising_mid.current_density()));
    assert!((0x8ffe..=0x9000).contains(&rising_end.current_density()));
    assert_eq!(h, 16_392_447_602_432_487_688);

    for (dur, clock) in [
        (i16::MAX, 0),
        (i16::MAX, i32::from(i16::MAX)),
        (i16::MAX, i32::MIN),
        (i16::MAX, i32::MAX),
        (1, -5),
    ] {
        let extreme = ParticleClockState {
            phase: 0,
            clock,
            transitioning: true,
            transition_duration: dur,
            start_density: 0x1000,
            target_density: 0x9000,
        };
        assert!((0x1000..=0x9000).contains(&extreme.current_density()));
    }

    let mut data = synthetic_m3_data(2, 0, Vec::new());
    data.particle_clock_def = Some(crate::data::ParticleClockDef {
        flags: 0,
        x0_density: 0x100,
        x1_density: 0x100,
        y0_density: 0x100,
        y1_density: 0x100,
        phases: [crate::data::ParticlePhaseDef {
            duration_base: 30,
            duration_range: 0,
            density_base: 0x4000,
            density_range: 0,
            transition_base: 30,
            transition_range: 0,
        }; 2],
    });
    data.particle_density_current = 0x4000;
    assert_eq!(data.weather_dud_fraction(0, 0), 0x4000);
    data.particle_density_mult = 0x80;
    assert_eq!(data.weather_dud_fraction(0, 0), 0x2000);
    data.particle_density_mult = 0x200;
    assert_eq!(data.weather_dud_fraction(0, 0), 0x8000);
    data.particle_density_mult = 0;
    assert_eq!(data.weather_dud_fraction(0, 0), 0);
}
