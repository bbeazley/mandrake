use crate::unit_anim::ShadowSprite;
use mandrake_common::{FourCC, LocalRandom};
use mandrake_math::engine::{arctangent, trig_tables};
use mandrake_sim::CombatEvent;
use mandrake_sim::fire::MirrorGroup;
use mandrake_sim::map_actions::LocalGroupAction;
use mandrake_sim::projectile_groups::ProjectileCatalog;
use mandrake_tag::mesh::{MarkerEntry, MarkerPaletteEntry};
use mandrake_view::landscape::OverlayMode;
use mandrake_view::view_region::ViewRegion;

use super::definition::{
    FLAG_EVEN_ANGLES, FLAG_FIRST_FRAME, FLAG_INHERIT_COLOR_TABLE, FLAG_MEDIA_SURFACE,
    FLAG_ON_DURATION, FLAG_START_COUNT, FLAG_UPDATE_UNSEEN,
};
use super::physics::{
    Motion, move_converge, move_orbit, move_pull, packed, short_speed, start_orbit, trig_index,
};
use super::system::{GroupState, Projectile};
use super::*;

#[test]
fn a_frame_with_a_descriptor_adds_a_pool_under_the_surface() {
    let reference = FourCC::new(*b"kefc");
    let shadow = |flags| ShadowSprite {
        flags,
        offset_x: 16 << 10,
        offset_y: 8 << 10,
        width: 2,
        height: 2,
        pixels: vec![255u8; 4].into(),
    };
    let mut sprites = LocalSprites::default();
    sprites
        .overlays
        .insert((reference, 3), vec![Some(shadow(1)), None, Some(shadow(0))]);
    let pool = LocalSurface {
        collection_reference: reference,
        sequence: 3,
        frame: 0,
        view: 0,
        world: [1000, 2000, 0],
        above_ground: 0,
        facing: 0,
        transparency: 0x3fff,
        scale_x: 256,
        scale_y: 256,
        velocity: [0; 3],
        permutation: 0,
        media_surface: false,
        reflection: None,
    };
    let (eye, depth) = ([1000, 2000, 1000], [0, 0, 16384]);
    let overlay = |s: LocalSurface| {
        let mut o = sprites.overlays(&[s], eye, depth);
        let first = o.pop();
        assert!(o.is_empty());
        first.map(|o| {
            let o = o.overlay();
            (o.x, o.y, o.intensity, o.mode)
        })
    };
    assert_eq!(
        overlay(pool),
        Some((
            984,
            1992,
            ((0xc0 * 0xffff) >> 8) as u16,
            OverlayMode::Lighten
        ))
    );
    let above = |above_ground, frame| LocalSurface {
        above_ground,
        frame,
        ..pool
    };
    assert_eq!(overlay(above(1024, 0)), None);
    assert_eq!(
        overlay(above(512, 0)),
        Some((984, 1992, 0x6000, OverlayMode::Lighten))
    );
    assert_eq!(
        overlay(above(1024, 2)),
        Some((984 + 511, 1992 + 511, 0x8000, OverlayMode::Darken))
    );
    assert_eq!(overlay(above(0, 1)), None);
    assert_eq!(overlay(above(0, 3)), None);
    assert_eq!(
        overlay(LocalSurface {
            sequence: 4,
            ..pool
        }),
        None
    );
    let reflection = LocalSurface {
        reflection: Some(0),
        ..pool
    };
    assert_eq!(overlay(reflection), None);
    let media_surface = LocalSurface {
        media_surface: true,
        ..pool
    };
    assert_eq!(overlay(media_surface), None);
    let behind = LocalSurface {
        world: [1000, 2000, 2000],
        ..pool
    };
    assert_eq!(overlay(behind), None);
    let faint = LocalSurface {
        transparency: 0xff00,
        ..pool
    };
    assert_eq!(overlay(faint), None);
}

fn dwbs() -> LocalDefinition {
    let mut data = vec![0u8; 0x80];
    data[..0x20].copy_from_slice(&[
        0x01, 0x81, 0x8d, 0x52, b'd', b'w', b'n', b't', b'b', b'o', b's', b'r', 0x00, 0x1a, 0xff,
        0xff, 0x00, 0xd9, 0x00, 0x41, 0x00, 0xcc, 0x00, 0x81, 0x00, 0x0e, 0x00, 0x00, 0, 0, 0, 0,
    ]);
    data[0x2c..0x32].copy_from_slice(&[0, 4, 0, 0, 0, 0x1e]);
    let mut phys = vec![0u8; 0x40];
    phys[0x1c..0x20].copy_from_slice(&[0, 0x0a, 0, 0]);
    phys[0x28..0x2c].copy_from_slice(&[0, 2, 0, 1]);
    LocalDefinition::parse(FourCC::new(*b"dwbs"), &data, |id| {
        (id == FourCC::new(*b"bosr")).then(|| phys.clone())
    })
    .unwrap()
}

fn sequence() -> LocalSequence {
    LocalSequence {
        frames: 6,
        ticks_per_frame: 4,
        key_frame: 0,
        loop_frame: 0,
        stored_view: false,
        views: 1,
        permutations: 1,
        sounds: [false; 3],
    }
}

#[test]
fn a_mirror_group_draws_its_groups_projectiles_at_its_point() {
    let mut data = vec![0u8; 0x80];
    data[..0x38].copy_from_slice(&[
        0x04, 0x40, 0x0c, 0x50, b'f', b'i', b'r', b'e', 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 1, 1, 0,
        0, 0, 1, 0, 0, 0x31, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0x34, 0, 0, 0, 0x3c, 0, 0, 0, 0x5b,
        0, 0, 0, 0, 0, 0x3c, 0, 0x3d, 0, 0, 0, 0,
    ]);
    let flame = LocalDefinition::parse(FourCC::new(*b"fire"), &data, |_| None).unwrap();
    assert_eq!(flame.physics, None);
    assert_eq!(flame.flags & (FLAG_MEDIA_SURFACE | 0x100_0000), 0);
    let mut smoke = flame;
    smoke.tag = FourCC::new(*b"smff");
    let mut l = LocalProjectiles::new(1);
    l.add_definition(flame, sequence());
    l.add_definition(smoke, sequence());
    l.start_ambient(None, true, None, [0x8000, 0x8000]);
    let height = |_: i32, _: i32| 0;
    let none = |_: ObjectRef| None;
    for _ in 0..0x80 {
        l.update(1, &world(&none, &height));
    }
    assert!(l.active() > 0);
    assert_eq!(l.surfaces(0x10000, &view(&height)), []);

    let mirror = MirrorGroup {
        flame: true,
        slot: 2,
        point: [0x1100, 0x2300, 40],
        lifetime: 10,
        fade_in: 0x96,
        fade_out: 0x96,
        strength: 0x4000,
        state: 0,
        ticks: 0,
    };
    let mirrors = [None, Some(mirror)];
    let drawn = l.surfaces(
        0x10000,
        &SurfaceView {
            mirrors: &mirrors,
            ..view(&height)
        },
    );
    let group = l.flame_groups[2].unwrap();
    let of_group: Vec<_> = l
        .projectiles
        .iter()
        .flatten()
        .filter(|p| p.group == group)
        .collect();
    assert_eq!(drawn.len(), of_group.len());
    assert!(!drawn.is_empty());
    for (s, p) in drawn.iter().zip(of_group) {
        assert_eq!(s.world[0], 0x1100 + p.relative[0]);
        assert_eq!(s.world[1], 0x2300 + p.relative[1]);
        assert_eq!(s.world[2], 40 + p.relative[2]);
        assert_eq!(s.transparency, !0x3fffu16);
        assert_eq!(s.scale_x, p.scale);
    }

    l.collections
        .insert(FourCC::new(*b"fire"), FourCC::new(*b"fire"));
    l.follow_mirrors(&mirrors);
    for _ in 0..8 {
        l.new_projectile(group, Motion::at_rest([3, 4, 5], 0));
    }
    let stains = l.take_stains();
    assert_eq!(stains.len(), 7);
    assert_eq!(stains[0].point, [0x1103, 0x2304, 0]);
    assert_eq!(stains[0].sequence, 1);
    l.follow_mirrors(&mirrors);
    l.new_projectile(group, Motion::at_rest([3, 4, 5], 0));
    assert_eq!(l.take_stains(), []);
    let smoke_mirror = MirrorGroup {
        flame: false,
        slot: 0,
        ..mirror
    };
    l.follow_mirrors(&[Some(smoke_mirror)]);
    l.new_projectile(l.smoke_groups[0].unwrap(), Motion::at_rest([3, 4, 5], 0));
    assert_eq!(l.take_stains(), []);
}

#[test]
fn the_tags_fields() {
    let d = dwbs();
    assert_eq!(d.flags, 0x0181_8d52);
    assert_eq!(d.collection_reference, FourCC::new(*b"dwnt"));
    assert_eq!(d.sequence, 26);
    assert_eq!(d.count, (14, 0));
    assert_eq!(d.scale, (0xd9, 0x41));
    assert_eq!(d.transfer, 4);
    assert_eq!(d.start_period, (30, 0));
    let Some(LocalPhysics::Drift(p)) = d.physics else {
        panic!("type 0");
    };
    assert_eq!(p.velocity[2], 0x000a_0000);
}

fn world<'a>(
    object: &'a dyn Fn(ObjectRef) -> Option<[i32; 3]>,
    height: &'a dyn Fn(i32, i32) -> i32,
) -> LocalWorld<'a> {
    LocalWorld {
        size: [1 << 20, 1 << 20],
        height,
        wind: None,
        object,
        cell_bits: &|_, _| None,
        tfl_cell: None,
        tfl_drawn: None,
    }
}

fn view<'a>(height: &'a dyn Fn(i32, i32) -> i32) -> SurfaceView<'a> {
    SurfaceView {
        eye: [0, 0, 5000],
        height,
        media_height: height,
        region: None,
        media_transparency: 0,
        reflective: &|_, _| false,
        mirrors: &[],
    }
}

fn marker(flags: u32, palette_index: i16, marker_id: i16, x: i32) -> MarkerEntry {
    let mut type_data = [0; 32];
    type_data[0] = 0x40;
    MarkerEntry {
        flags,
        marker_type: MarkerPaletteEntry::TYPE_WAYPOINT,
        palette_index,
        marker_id,
        difficulty_flags: 0,
        x,
        y: 0x2000,
        z: 0x100,
        yaw: 0x4000,
        pitch: 0,
        roll: 0,
        type_data,
    }
}

fn palette(tag_id: FourCC) -> MarkerPaletteEntry {
    MarkerPaletteEntry {
        marker_type: MarkerPaletteEntry::TYPE_WAYPOINT,
        flags: 0,
        tag_id,
        user_data: [0; 24],
    }
}

#[test]
fn markers_start_at_load_or_by_their_action_and_start_again_after_their_group_is_deleted() {
    let d = dwbs();
    let mut l = LocalProjectiles::new(1);
    l.add_definition(d, sequence());
    l.start_markers(
        &[palette(d.tag)],
        &[marker(0, 0, 10000, 0x1000), marker(1, 0, 10001, 0x3000)],
    );
    let groups = |l: &LocalProjectiles| {
        let mut v: Vec<_> = l
            .groups
            .iter()
            .flatten()
            .map(|g| (g.identifier.unwrap(), g.center[0], g.facing))
            .collect();
        v.sort_unstable();
        v
    };
    assert_eq!(groups(&l), [(10000, 0x1000, 0x4000)]);
    let action = |groups: &[i16], on, off, opacity| LocalGroupAction {
        groups: groups.to_vec(),
        on,
        off,
        opacity,
    };
    l.run_group_action(&action(&[10000, 10001, 9], true, false, None));
    assert_eq!(
        groups(&l),
        [(10000, 0x1000, 0x4000), (10001, 0x3000, 0x4000)]
    );
    let of = |l: &LocalProjectiles, id| {
        *l.groups
            .iter()
            .flatten()
            .find(|g| g.identifier == Some(id))
            .unwrap()
    };
    l.run_group_action(&action(&[10001], false, false, Some(0x12345)));
    assert_eq!(of(&l, 10001).opacity, 0xffff);
    l.run_group_action(&action(&[10001], false, false, Some(0x1234)));
    assert_eq!(of(&l, 10001).opacity, 0x1234);
    assert_eq!(of(&l, 10000).opacity, 0xffff);

    l.run_group_action(&action(&[10001], false, true, None));
    assert_eq!(of(&l, 10001).state, GroupState::Ending);
    assert_eq!(of(&l, 10000).state, GroupState::Starting);
    let at = l
        .markers
        .iter()
        .position(|m| m.identifier == 10001)
        .unwrap();
    let group = l.markers[at].group.unwrap();
    l.delete_group(group);
    assert_eq!(l.markers[at].group, None);
    l.run_group_action(&action(&[10001], true, false, None));
    assert_eq!(of(&l, 10001).state, GroupState::Starting);
}

#[test]
fn a_reflected_group_draws_again_only_on_a_reflective_cell_in_the_region() {
    let mut d = dwbs();
    d.physics = None;
    d.flags = 0x0100_0000 | FLAG_FIRST_FRAME;
    d.transfer = 0;
    d.outward = (0, 0);
    d.height = 0;
    d.count = (1, 0);
    let mut l = LocalProjectiles::new(1);
    l.add_definition(d, sequence());
    l.new_group(&NewGroup {
        definition: d.tag,
        point: [3 << 9 | 10, 1 << 9 | 20, 600],
        central: None,
        target: None,
        opacity: 0xffff,
        facing: 0,
    })
    .unwrap();
    let height = |_: i32, _: i32| 0;
    let none = |_: ObjectRef| None::<[i32; 3]>;
    l.update(1, &world(&none, &height));
    let region = water_region();
    let media = |_: i32, _: i32| 512;
    let reflective = |x: i32, y: i32| (x >> 9, y >> 9) == (3, 1);
    let mut v = SurfaceView {
        eye: [0, 0, 5000],
        height: &height,
        media_height: &media,
        region: Some(&region),
        media_transparency: 0x8000,
        reflective: &reflective,
        mirrors: &[],
    };
    let drawn = l.surfaces(0x10000, &v);
    assert_eq!(drawn.len(), 2);
    assert_eq!(drawn[0].reflection, None);
    assert_eq!(drawn[0].transparency, !0xfffdu16);
    assert_eq!(drawn[1].reflection, Some(512));
    assert_eq!(drawn[1].world, drawn[0].world);
    assert_eq!(!drawn[1].transparency, ((0xfffdu32 * 0x7fff) >> 16) as u16);

    let dry = |_: i32, _: i32| false;
    v.reflective = &dry;
    assert_eq!(l.surfaces(0x10000, &v).len(), 1);
    v.reflective = &reflective;
    v.region = None;
    assert_eq!(l.surfaces(0x10000, &v).len(), 1);
}

#[test]
fn a_sequence_asks_for_its_sounds_at_the_first_frame_the_key_frame_and_the_wrap() {
    let mut d = dwbs();
    d.physics = None;
    d.flags = FLAG_FIRST_FRAME;
    d.outward = (0, 0);
    d.count = (1, 0);
    d.speed = (0x100, 0);
    let mut s = sequence();
    s.frames = 3;
    s.ticks_per_frame = 2;
    s.key_frame = 1;
    s.sounds = [true, true, true];
    let mut l = LocalProjectiles::new(1);
    l.add_definition(d, s);
    l.collections
        .insert(d.collection_reference, FourCC::new(*b"coll"));
    l.new_group(&NewGroup {
        definition: d.tag,
        point: [0x1000, 0x1000, 0],
        central: None,
        target: None,
        opacity: 0xffff,
        facing: 0,
    })
    .unwrap();
    let height = |_: i32, _: i32| -1000;
    let none = |_: ObjectRef| None::<[i32; 3]>;
    let mut heard = Vec::new();
    for tick in 0..8 {
        l.update(1, &world(&none, &height));
        for s in l.take_sounds() {
            assert_eq!(s.collection, FourCC::new(*b"coll"));
            assert_eq!(s.object, -1);
            heard.push((
                tick,
                s.sounds.first,
                s.sounds.key,
                s.sounds.last,
                s.world[0],
            ));
        }
    }
    assert_eq!(
        heard,
        [
            (0, true, false, false, 0),
            (1, false, true, false, 0x1000),
            (5, false, false, true, 0x1000),
            (7, false, true, false, 0x1000),
        ]
    );
}

#[test]
fn physics_type_3_is_drawn_to_the_center_within_its_speed_limit() {
    let ph = PullPhysics {
        on_ground: false,
        speed_limit: 0x14_0000,
        pull: 0x147,
        height: -3,
    };
    let mut p = Projectile {
        group: 0,
        velocity: [0; 3],
        period: 0,
        clock: 0,
        rising: 0,
        relative: [1000, 0, 7],
        world: None,
        facing: 0,
        scale: 0x100,
        frame: 0,
        tick: 0,
        ticks_per_frame: 1,
        permutation: 0,
        age: 0,
        lifetime: 0,
        serial: 0,
    };
    let ground = |_: i32, _: i32| 40;
    move_pull(&mut p, &ph, 1, [100, 100, 10], &ground);
    assert_eq!(p.velocity[0], -1000 * 0x147);
    assert_eq!(p.relative, [1000 + ((-1000 * 0x147) >> 16), 0, 7]);
    for _ in 0..200 {
        move_pull(&mut p, &ph, 1, [100, 100, 10], &ground);
        assert!(p.velocity[0].abs() <= ph.speed_limit);
    }
    let on_ground = PullPhysics {
        on_ground: true,
        ..ph
    };
    move_pull(&mut p, &on_ground, 1, [100, 100, 10], &ground);
    assert_eq!(p.relative[2], -3 - 10 + 40);
}

fn coef() -> LocalDefinition {
    let hex = |s: &str| -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    let mut data = hex(concat!(
        "01203300696e6d65636f6566000effff004c000000cc00650005000000000100",
        "000000000000001e000000000000020000000000000f00000000000000000000",
    ));
    data.resize(0x80, 0);
    let mut phys = hex("000100000000000000000258000000660000051e");
    phys.resize(0x40, 0);
    LocalDefinition::parse(FourCC::new(*b"coef"), &data, |id| {
        (id == FourCC::new(*b"coef")).then(|| phys.clone())
    })
    .unwrap()
}

#[test]
fn a_confused_monsters_group_follows_it_and_is_drawn_only_where_it_is_seen() {
    let mut l = LocalProjectiles::new(1);
    l.add_definition(coef(), sequence());
    let object = ObjectRef {
        index: 51,
        identifier: -77,
    };
    l.start_for_event(&CombatEvent::MonsterLocalGroup {
        tick: 1361,
        monster: 51,
        local_group: FourCC::new(*b"coef"),
        object: object.index,
        identifier: object.identifier,
    });
    let g = l.groups.iter().position(Option::is_some).unwrap();
    assert_eq!(l.monster_groups.get(&51), Some(&g));
    assert_eq!(l.group_states(), [(5, 5, 0, 0)]);
    assert_eq!(l.groups[g].unwrap().center, [0, 0, 0x200]);
    let height = |_: i32, _: i32| -1000;
    let at = [38755, 32635, -328];
    let here = move |o: ObjectRef| (o == object).then_some(at);
    let with_bits = |bits: Option<u32>| {
        move |o: ObjectRef, p: [i32; 3]| bits.filter(|_| o == object && p == at)
    };
    let unseen = with_bits(Some(0));
    for _ in 0..30 {
        let mut world = world(&here, &height);
        world.cell_bits = &unseen;
        l.update(1, &world);
    }
    let group = l.groups[g].unwrap();
    assert_eq!(l.group_states(), [(5, 5, 0, 0)]);
    assert_eq!(group.center, [at[0], at[1], at[2] + 0x200]);
    assert_eq!((group.visible, group.opacity), (false, 0));
    assert!(l.surfaces(0x10000, &view(&height)).is_empty());
    for p in l.projectiles.iter().flatten() {
        let w = p.world.unwrap();
        assert!(
            (w[0] - at[0]).abs() < 0x400 && (w[1] - at[1]).abs() < 0x400,
            "{w:?}"
        );
    }
    let half = with_bits(Some(1));
    let mut world = world(&here, &height);
    world.cell_bits = &half;
    l.update(1, &world);
    let group = l.groups[g].unwrap();
    assert_eq!(
        (group.state, group.visible, group.opacity),
        (GroupState::On, true, 0x8000)
    );
    let seen = with_bits(Some(3));
    world.cell_bits = &seen;
    l.update(1, &world);
    assert_eq!(l.groups[g].unwrap().opacity, 0xffff);
    assert_eq!(l.surfaces(0x10000, &view(&height)).len(), l.active());
    l.start_for_event(&CombatEvent::MonsterLocalGroupOff {
        tick: 1961,
        monster: 51,
    });
    assert!(l.monster_groups.is_empty());
    assert_eq!(l.groups[g].unwrap().state, GroupState::Ending);
}

#[test]
fn a_bottle_grows_its_smoke_and_it_runs_out_when_the_bottle_is_gone() {
    let mut l = LocalProjectiles::new(1);
    l.add_definition(dwbs(), sequence());
    let central = ObjectRef {
        index: 7,
        identifier: -3,
    };
    l.new_group(&NewGroup {
        definition: FourCC::new(*b"dwbs"),
        point: [1000, 1000, 100],
        central: Some(central),
        target: None,
        opacity: 0xffff,
        facing: 0,
    })
    .unwrap();
    assert_eq!(l.active(), 0);
    let height = |_: i32, _: i32| -1000;
    let here = |_: ObjectRef| Some([1000, 1000, 100]);
    for _ in 0..15 {
        l.update(1, &world(&here, &height));
    }
    let halfway = l.active();
    assert!((6..=8).contains(&halfway), "{halfway}");
    for _ in 0..20 {
        l.update(1, &world(&here, &height));
    }
    assert!(l.active() >= 12, "{}", l.active());
    let drawn = l.surfaces(0x10000, &view(&height));
    assert_eq!(drawn.len(), l.active());
    assert!(drawn.iter().all(|s| s.world[2] > 100));
    let gone = |_: ObjectRef| None;
    for _ in 0..40 {
        l.update(1, &world(&gone, &height));
    }
    assert_eq!(l.active(), 0);
    assert!(l.groups.iter().all(Option::is_none));
}

#[test]
fn the_transfer_of_the_sequence_fades_it_out() {
    let mut l = LocalProjectiles::new(1);
    l.add_definition(dwbs(), sequence());
    l.new_group(&NewGroup {
        definition: FourCC::new(*b"dwbs"),
        point: [1000, 1000, 100],
        central: None,
        target: None,
        opacity: 0xffff,
        facing: 0,
    })
    .unwrap();
    let height = |_: i32, _: i32| -1000;
    let none = |_: ObjectRef| None::<[i32; 3]>;
    for _ in 0..31 {
        l.update(1, &world(&none, &height));
    }
    for s in l.surfaces(0x10000, &view(&height)) {
        assert!(s.transparency < 0xffff || s.frame == 5);
    }
}

#[test]
fn history_is_where_a_frame_right_after_a_tick_draws() {
    let mut l = LocalProjectiles::new(2);
    l.add_definition(dwbs(), sequence());
    let height = |_: i32, _: i32| -1000;
    let none = |_: ObjectRef| None::<[i32; 3]>;
    l.new_group(&NewGroup {
        definition: FourCC::new(*b"dwbs"),
        point: [1000, 1000, 100],
        central: None,
        target: None,
        opacity: 0xffff,
        facing: 0,
    });
    for _ in 0..31 {
        l.update(1, &world(&none, &height));
    }
    l.record_history();
    let before = l.surfaces(0, &view(&height));
    l.update(1, &world(&none, &height));
    let after = l.surfaces(0, &view(&height));
    assert_eq!(before[0].world, after[0].world);
}

fn fosp() -> LocalDefinition {
    let mut data = vec![0u8; 0x80];
    data[..0x20].copy_from_slice(&[
        0x02, 0x80, 0x94, 0x10, b'w', b'a', b't', b'e', 0xff, 0xff, 0xff, 0xff, 0x00, 0x03, 0xff,
        0xff, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x01, 0x00, 0x0a, 0x00, 0x06, 0, 0, 0,
        0x9a,
    ]);
    data[0x20..0x24].copy_from_slice(&[0, 0, 0x02, 0x67]);
    data[0x2c..0x32].copy_from_slice(&[0, 4, 0, 0, 0, 0x1e]);
    LocalDefinition::parse(FourCC::new(*b"fosp"), &data, |_| None).unwrap()
}

fn splashes(sequence_frames: i16) -> LocalProjectiles {
    let mut l = LocalProjectiles::new(3);
    l.add_definition(
        fosp(),
        LocalSequence {
            frames: sequence_frames,
            ..sequence()
        },
    );
    l.start_ambient(
        None,
        false,
        Some(AmbientSource {
            group: FourCC::new(*b"fosp"),
            tries: 1,
            period: 8,
        }),
        [1 << 16, 1 << 16],
    );
    l
}

fn water_region() -> ViewRegion {
    ViewRegion {
        first_row: 1,
        last_row: 3,
        spans: vec![(2, 5), (2, 5)],
        ..ViewRegion::default()
    }
}

fn water_cell(col: i32, _row: i32) -> (u16, i16) {
    (if col == 3 { 0x1800 } else { 0x1000 }, -64)
}

#[test]
fn a_tag_without_physics_is_loaded() {
    let d = fosp();
    assert_eq!(d.physics, None);
    assert_eq!(d.flags & FLAG_MEDIA_SURFACE, FLAG_MEDIA_SURFACE);
    assert_eq!(d.sequence, 3);
    assert_eq!(d.count, (10, 6));
    assert_eq!(d.speed, (0x100, 0x101));
}

#[test]
fn the_group_makes_its_first_ones_at_load_and_no_more() {
    let mut l = splashes(5);
    let first = l.active();
    assert!((10..16).contains(&first), "{first}");
    let height = |_: i32, _: i32| 0;
    let none = |_: ObjectRef| None::<[i32; 3]>;
    let w = world(&none, &height);
    for _ in 0..41 {
        l.update(1, &w);
    }
    assert_eq!(l.active(), 0);
    assert_eq!(l.group_states(), vec![(-1, 0, 1, 0)]);
}

#[test]
fn splashes_fall_on_media_cells_of_the_region_every_period_plus_one_ticks() {
    let mut l = splashes(5);
    let at_load = l.active();
    let region = water_region();
    let intensity = |_: i32, _: i32| u16::MAX;
    let w = AmbientWorld {
        region: &region,
        cell: &water_cell,
        splash_intensity: &intensity,
    };
    assert!(l.ambient_due(0));
    l.build_ambient(&w);
    assert_eq!(l.active() - at_load, 2);
    for _ in 0..8 {
        assert!(!l.ambient_due(1));
    }
    assert!(l.ambient_due(1));
    l.build_ambient(&w);
    assert_eq!(l.active() - at_load, 4);
    for p in l.projectiles.iter().flatten().skip(at_load) {
        assert!(p.world.is_none(), "not drawn before the next update");
    }
    let g = l.groups[0].as_ref().unwrap();
    for p in l
        .projectiles
        .iter()
        .flatten()
        .filter(|p| p.velocity == [0; 3])
    {
        let [x, y, z] = [0, 1, 2].map(|i| p.relative[i] + g.center[i]);
        if z != -64 {
            continue;
        }
        assert_eq!(x >> 9, 3);
        assert!((1..3).contains(&(y >> 9)), "{y}");
    }
}

#[test]
fn no_intensity_no_splash() {
    let mut l = splashes(5);
    let at_load = l.active();
    let region = water_region();
    let intensity = |_: i32, _: i32| 0u16;
    assert!(l.ambient_due(0));
    l.build_ambient(&AmbientWorld {
        region: &region,
        cell: &water_cell,
        splash_intensity: &intensity,
    });
    assert_eq!(l.active(), at_load);
}

#[test]
fn a_media_surface_sprite_is_on_the_media_in_the_region_and_fades_with_the_media() {
    let mut l = splashes(5);
    l.projectiles.fill(None);
    let a = l.splashes.unwrap();
    l.groups[a.group].as_mut().unwrap().count = 0;
    l.create_stationary(a.group, [3 << 9 | 10, 1 << 9 | 20, -64]);
    let height = |_: i32, _: i32| 1000;
    let none = |_: ObjectRef| None::<[i32; 3]>;
    l.update(1, &world(&none, &height));
    let region = water_region();
    let media_height = |_: i32, _: i32| -64;
    let mut v = SurfaceView {
        eye: [0, 0, 5000],
        height: &height,
        media_height: &media_height,
        region: Some(&region),
        media_transparency: 0x8000,
        reflective: &|_, _| false,
        mirrors: &[],
    };
    let drawn = l.surfaces(0x10000, &v);
    assert_eq!(drawn.len(), 1);
    assert!(drawn[0].media_surface);
    assert_eq!(drawn[0].world, [3 << 9 | 10, 1 << 9 | 20, -64]);
    let alpha = !drawn[0].transparency;
    assert!((0x7000..=0x8000).contains(&alpha), "{alpha:#x}");
    let far = ViewRegion {
        first_row: 50,
        last_row: 51,
        spans: vec![(0, 1)],
        ..ViewRegion::default()
    };
    v.region = Some(&far);
    assert!(l.surfaces(0x10000, &v).is_empty());
}

#[test]
fn tfl_splashes_draw_as_tfl_1_5_does() {
    let mut l = LocalProjectiles::with_rules(3, Rules::Tfl);
    let mut d = fosp();
    d.flags |= FLAG_UPDATE_UNSEEN;
    l.add_definition(
        d,
        LocalSequence {
            frames: 4,
            ..sequence()
        },
    );
    let source = AmbientSource {
        group: FourCC::new(*b"fosp"),
        tries: 4,
        period: 3,
    };
    l.start_ambient(None, false, Some(source), [1 << 16, 1 << 16]);
    assert_eq!(l.counts(), (0, 1));
    let mut expected = l.random;
    let cell = |col: i32, _: i32| if col == 3 { 0x10 } else { 0x08 };
    let all = |_: i32, _: i32| 0xffff;
    assert_eq!(l.build_tfl_ambient(1, &water_region(), &cell, &all), 8);
    for _ in 0..8 * 4 {
        expected.next_u16();
    }
    assert_eq!(
        {
            let mut r = l.random;
            r.next_u16()
        },
        expected.next_u16()
    );
    let points: Vec<[i32; 3]> = l
        .projectiles
        .iter()
        .flatten()
        .map(|p| [0, 1, 2].map(|i| p.relative[i] + l.groups[p.group].unwrap().center[i]))
        .collect();
    assert!(
        points
            .iter()
            .all(|p| p[0] >> 10 == 3 && (1..3).contains(&(p[1] >> 10)) && p[2] == 0),
        "{points:?}"
    );
    assert!(l.projectiles.iter().flatten().all(|p| p.facing == 0));
    assert_eq!(l.build_tfl_ambient(3, &water_region(), &cell, &all), 0);
    assert_eq!(l.build_tfl_ambient(1, &water_region(), &cell, &all), 8);
    let ground = |_: i32, _: i32| 0;
    let object = |_: ObjectRef| None;
    l.set_view_cells(Some([2, 5, 1, 3]));
    l.update(1, &world(&object, &ground));
    let v = view(&ground);
    assert!(l.surfaces(0x10000, &v).is_empty());
    l.update(1, &world(&object, &ground));
    let mut v = view(&ground);
    v.reflective = &|x, _| x >> 10 == 3;
    assert_eq!(l.surfaces(0x10000, &v).len(), 16);
    v.reflective = &|_, _| false;
    assert!(l.surfaces(0x10000, &v).is_empty());
    l.set_view_cells(Some([40, 50, 40, 50]));
    l.update(1, &world(&object, &ground));
    v.reflective = &|_, _| true;
    assert!(l.surfaces(0x10000, &v).is_empty());
    for g in l.groups.iter_mut().flatten() {
        g.definition.flags &= !FLAG_UPDATE_UNSEEN;
    }
    let before = l.projectiles.clone();
    l.update(1, &world(&object, &ground));
    assert_eq!(l.projectiles, before);
}

#[test]
fn tfl_draws_follow_each_groups_update_once_a_frame() {
    let mut l = LocalProjectiles::with_rules(3, Rules::Tfl);
    let mut d = fosp();
    d.flags |= FLAG_UPDATE_UNSEEN;
    l.add_definition(
        d,
        LocalSequence {
            frames: 4,
            ..sequence()
        },
    );
    let source = AmbientSource {
        group: FourCC::new(*b"fosp"),
        tries: 4,
        period: 3,
    };
    l.start_ambient(None, false, Some(source), [1 << 16, 1 << 16]);
    let cell = |col: i32, _: i32| if col == 3 { 0x10 } else { 0x08 };
    let all = |_: i32, _: i32| 0xffff;
    assert_eq!(l.build_tfl_ambient(1, &water_region(), &cell, &all), 8);
    let ground = |_: i32, _: i32| 0;
    let object = |_: ObjectRef| None;
    l.set_view_cells(Some([2, 5, 1, 3]));
    l.update(1, &world(&object, &ground));
    let reflective = |x: i32, _: i32| (if x >> 10 == 3 { 0x38 } else { 0 }, false);
    let in_reach = |w: [i32; 3]| w[1] >> 10 == 1;
    let mut w = world(&object, &ground);
    w.tfl_cell = Some(&reflective);
    w.tfl_drawn = Some(&in_reach);
    let reached = l
        .projectiles
        .iter()
        .flatten()
        .filter(|p| p.world.is_some_and(|w| w[1] >> 10 == 1))
        .count();
    assert!(reached > 0 && reached < 8, "{reached}");
    for ticks in [1, 0, 0] {
        let mut expected = l.random;
        for _ in 0..reached {
            expected.next_u16();
        }
        let relatives = |l: &LocalProjectiles| -> Vec<Option<[i32; 3]>> {
            l.projectiles
                .iter()
                .map(|p| p.map(|p| p.relative))
                .collect()
        };
        let before = relatives(&l);
        l.update(ticks, &w);
        let mut now = l.random;
        assert_eq!(now.next_u16(), expected.next_u16(), "{ticks} ticks");
        if ticks == 0 {
            assert_eq!(relatives(&l), before);
        }
    }
}

#[test]
fn both_games_keep_type_0s_square_root_as_a_short() {
    assert_eq!(short_speed(0x7fff), 0x7fff);
    assert_eq!(short_speed(0x8000), -0x8000);
    assert_eq!(short_speed(46341), 46341 - 0x10000);
    let mut l = LocalProjectiles::new(5);
    let mut d = myth2_crco();
    d.physics = Some(LocalPhysics::Drift(DriftPhysics {
        flags: 2,
        acceleration: [0x60_0000, 0x60_0000, 0],
        velocity: [0; 3],
        velocity_range: [0; 3],
        jitter: [0; 3],
    }));
    d.count = (1, 0);
    l.add_definition(d, sequence());
    l.new_group(&NewGroup {
        definition: d.tag,
        point: [0x8000, 0x8000, 0x400],
        central: None,
        target: None,
        opacity: 0xffff,
        facing: 0,
    })
    .unwrap();
    let ground = |_: i32, _: i32| 0;
    let object = |_: ObjectRef| None;
    l.update(1, &world(&object, &ground));
    let p = l.projectiles.iter().flatten().next().unwrap();
    assert!(
        p.velocity[0] < -0x50_0000 && p.velocity[1] < -0x50_0000,
        "{:?}",
        p.velocity
    );
}

fn tfl_bytes(hex: &str, size: usize) -> Vec<u8> {
    let hex: String = hex.split_whitespace().collect();
    let mut out: Vec<u8> = (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    out.resize(size, 0);
    out
}

fn tfl_phys(id: FourCC) -> Option<Vec<u8>> {
    let hex = match &id.0 {
        b"crco" => "0004 0000 00000000 0000 0000 0000 4000 00000000 ffe20000",
        b"tedi" => "0004 0000 00000001 0000 0000 2aaa 1555 00000000 ffe20000",
        b"crdi" => "0000 0000 00000003 00000000 00000000 00004ccc 003c0000 fff30000 fff70000",
        b"swar" => "0003 0000 00000001 003c0000 00000f5c 00000083 0200",
        b"teos" => "0001 0000 00000000 0000 01f4 00c9 00cd 00000000 00199999",
        _ => return None,
    };
    Some(tfl_bytes(hex, 0x40))
}

fn tfl_crco() -> LocalDefinition {
    let data = tfl_bytes(
        "00019ac9 72613031 6372636f 0000ffff 0065000b 01000000 00320000 00000c00 \
             00000801 0000005a 00000000 0000001e",
        0x80,
    );
    LocalDefinition::parse_with_rules(FourCC::new(*b"crco"), &data, tfl_phys, Rules::Tfl).unwrap()
}

fn lpgr_with(phys: &[u8; 4]) -> Vec<u8> {
    let mut data = tfl_bytes("00000800 72613031", 0x80);
    data[8..12].copy_from_slice(phys);
    data[0x0e..0x10].copy_from_slice(&[0xff, 0xff]);
    data[0x18..0x1a].copy_from_slice(&[0, 1]);
    data
}

#[test]
fn tfl_physics_flags_are_a_long_and_type_4_is_tfls() {
    let parse = |phys: &[u8; 4], rules| {
        LocalDefinition::parse_with_rules(FourCC::new(*phys), &lpgr_with(phys), tfl_phys, rules)
    };
    let drift = |d: Option<LocalDefinition>| match d.and_then(|d| d.physics) {
        Some(LocalPhysics::Drift(p)) => p.flags,
        other => panic!("{other:?}"),
    };
    assert_eq!(drift(parse(b"crdi", Rules::Tfl)), 3);
    assert_eq!(drift(parse(b"crdi", Rules::Myth2)), 3);
    assert!(matches!(
        parse(b"swar", Rules::Tfl).and_then(|d| d.physics),
        Some(LocalPhysics::Pull(PullPhysics {
            on_ground: true,
            speed_limit: 0x3c_0000,
            pull: 0x83,
            height: 0x200,
        }))
    ));
    assert_eq!(
        parse(b"crco", Rules::Myth2).and_then(|d| d.physics),
        tfl_crco().physics
    );
    assert_eq!(
        tfl_crco().physics,
        Some(LocalPhysics::Converge(ConvergePhysics {
            diverge: false,
            spin: 0,
            spin_range: 0,
            elevation: 0,
            elevation_range: 0x4000,
        }))
    );
    assert!(matches!(
        parse(b"tedi", Rules::Tfl).and_then(|d| d.physics),
        Some(LocalPhysics::Converge(ConvergePhysics {
            diverge: true,
            elevation: 0x2aaa,
            elevation_range: 0x1555,
            ..
        }))
    ));
    let Some(Some(LocalPhysics::Orbit(o))) = parse(b"teos", Rules::Tfl).map(|d| d.physics) else {
        panic!()
    };
    assert_eq!(
        (o.spin, o.spin_range, o.bob_height, o.bob_rate),
        (0x1f4, 0xc9, 0xcd, 0)
    );
    assert_eq!((o.radial_speed, o.rise), (0x19_9999, 0));
}

#[test]
fn tfl_physics_type_4_converges_on_the_centre_over_its_time() {
    let mut l = LocalProjectiles::with_rules(7, Rules::Tfl);
    let d = tfl_crco();
    l.add_definition(d, sequence());
    let center = [0x8000, 0x8000, 0x400];
    l.new_group(&NewGroup {
        definition: d.tag,
        point: center,
        central: None,
        target: None,
        opacity: 0xffff,
        facing: 0,
    })
    .unwrap();
    let mut r = l.random;
    let ground = |_: i32, _: i32| 0;
    let object = |_: ObjectRef| None;
    l.update(1, &world(&object, &ground));
    assert_eq!(l.counts().0, 50);
    r.next_u16();
    let radius = 0xc00 + ((i32::from(r.next_u16()) * 0x801) >> 16);
    let angle = r.next_u16();
    let elevation = ((u32::from(r.next_u16()) * 0x4000) >> 16) as u16;
    let trig = trig_tables();
    let now = 89 * radius / 90;
    let (ia, ie) = (trig_index(angle), trig_index(elevation));
    let flat = (i32::from(trig.cosine[ie]) * now) >> 14;
    let expected = [
        (i32::from(trig.cosine[ia]) * flat) >> 14,
        (i32::from(trig.sine[ia]) * flat) >> 14,
        (i32::from(trig.sine[ie]) * now) >> 14,
    ];
    let first = l
        .projectiles
        .iter()
        .flatten()
        .min_by_key(|p| p.serial)
        .unwrap();
    assert_eq!(first.relative, expected);
    assert_eq!(first.facing, arctangent(expected[0], expected[1]));
    for _ in 0..3 {
        r.next_u16();
    }
    for _ in 0..49 * 7 {
        r.next_u16();
    }
    assert_eq!(r, l.random);
    let Some(LocalPhysics::Converge(ph)) = d.physics else {
        panic!()
    };
    let mut p = *first;
    for _ in 1..92 {
        move_converge(&mut p, &ph, 1);
    }
    assert_eq!((p.clock, p.relative), (90, [0; 3]));
    let out = ConvergePhysics {
        diverge: true,
        ..ph
    };
    let mut p = *first;
    p.clock = 0;
    move_converge(&mut p, &out, 0);
    assert_eq!(p.relative, [0; 3]);
    move_converge(&mut p, &out, 90);
    let flat = (i32::from(trig.cosine[ie]) * radius) >> 14;
    assert_eq!(p.relative[0], (i32::from(trig.cosine[ia]) * flat) >> 14);
}

fn myth2_crco() -> LocalDefinition {
    let data = tfl_bytes(
        "00019ac9 636f7277 6372636f 0000 ffff 0065 000b 0100 001a 0032 0000 00000600 \
             00000401 0000005a 00000000 0000 0000 001e 0000 0000 0000 003c 0000 00000000 \
             00000000 0001 0001 0001",
        0x80,
    );
    let phys = tfl_bytes("0004 0000 00000000 0000 0000 0000 4000", 0x40);
    LocalDefinition::parse(FourCC::new(*b"crco"), &data, |id| {
        (id == FourCC::new(*b"crco")).then(|| phys.clone())
    })
    .unwrap()
}

#[test]
fn tfl_physics_type_1_faces_by_its_radial_speed() {
    let ph = OrbitPhysics {
        spin: 0x100,
        radial_speed: -0x1_0000,
        ..OrbitPhysics::default()
    };
    let mut p = Projectile {
        group: 0,
        velocity: [packed(0x1000, 0x100), 0x400, 0],
        period: 0x10000,
        clock: 0,
        rising: 0,
        relative: [0; 3],
        world: None,
        facing: 0,
        scale: 0x100,
        frame: 0,
        tick: 0,
        ticks_per_frame: 1,
        permutation: 0,
        age: 0,
        lifetime: 0,
        serial: 0,
    };
    let mut q = p;
    move_orbit(&mut p, &ph, 1, true);
    assert_eq!(p.facing, 0x1100);
    move_orbit(&mut q, &ph, 1, false);
    assert_eq!(q.facing, 0x9100);
    let mut data = lpgr_with(b"teos");
    data[0x18..0x1a].copy_from_slice(&[0, 4]);
    let made = |flags: u32| {
        let mut data = data.clone();
        data[..4].copy_from_slice(&(0x800 | flags).to_be_bytes());
        let d =
            LocalDefinition::parse_with_rules(FourCC::new(*b"teos"), &data, tfl_phys, Rules::Tfl)
                .unwrap();
        let mut l = LocalProjectiles::with_rules(3, Rules::Tfl);
        l.add_definition(d, sequence());
        l.new_group(&NewGroup {
            definition: d.tag,
            point: [0x8000, 0x8000, 0],
            central: None,
            target: None,
            opacity: 0xffff,
            facing: 0,
        });
        let ground = |_: i32, _: i32| 0;
        let object = |_: ObjectRef| None;
        l.update(1, &world(&object, &ground));
        l.projectiles
            .iter()
            .flatten()
            .map(|p| p.relative)
            .collect::<Vec<_>>()
    };
    assert_eq!(made(0).len(), 4);
    assert_eq!(made(0), made(FLAG_EVEN_ANGLES));
}

#[test]
fn tfl_physics_over_water_take_the_media_at_0() {
    let d = LocalDefinition::parse_with_rules(
        FourCC::new(*b"swar"),
        &lpgr_with(b"swar"),
        tfl_phys,
        Rules::Tfl,
    )
    .unwrap();
    let z = |bits: u8, pixel: bool| {
        let mut l = LocalProjectiles::with_rules(5, Rules::Tfl);
        l.add_definition(d, sequence());
        l.new_group(&NewGroup {
            definition: d.tag,
            point: [0x8000, 0x8000, 0x100],
            central: None,
            target: None,
            opacity: 0xffff,
            facing: 0,
        });
        let ground = |_: i32, _: i32| -0x300;
        let object = |_: ObjectRef| None;
        let cell = move |_: i32, _: i32| (bits, pixel);
        let mut w = world(&object, &ground);
        w.tfl_cell = Some(&cell);
        l.update(1, &w);
        l.projectiles.iter().flatten().next().unwrap().relative[2]
    };
    assert_eq!(z(0, true), 0x200 - 0x300 - 0x100);
    assert_eq!(z(0x08, false), 0x200 - 0x300 - 0x100);
    assert_eq!(z(0x08, true), 0x200 - 0x100);
    assert_eq!(z(0x10, false), 0x200 - 0x100);
    let mut data = lpgr_with(b"teos");
    data[..4].copy_from_slice(&0x804u32.to_be_bytes());
    let d = LocalDefinition::parse_with_rules(FourCC::new(*b"teos"), &data, tfl_phys, Rules::Tfl)
        .unwrap();
    let left = |bits: u8, pixel: bool| {
        let mut l = LocalProjectiles::with_rules(5, Rules::Tfl);
        l.add_definition(d, sequence());
        l.new_group(&NewGroup {
            definition: d.tag,
            point: [0x8000, 0x8000, -0x100],
            central: None,
            target: None,
            opacity: 0xffff,
            facing: 0,
        });
        let ground = |_: i32, _: i32| -0x1000;
        let object = |_: ObjectRef| None;
        let cell = move |_: i32, _: i32| (bits, pixel);
        let mut w = world(&object, &ground);
        w.tfl_cell = Some(&cell);
        l.update(1, &w);
        l.counts().0
    };
    assert_eq!(left(0, true), 1);
    assert_eq!(left(0x18, false), 1);
    assert_eq!(left(0x10, true), 0);
}

#[test]
fn delete_group_clears_stale_monster_and_ambient_holders() {
    let mut l = LocalProjectiles::new(7);
    let short_tag = FourCC::new(*b"shrt");
    let long_tag = FourCC::new(*b"long");
    let mut short_def = coef();
    short_def.tag = short_tag;
    short_def.flags = FLAG_ON_DURATION;
    short_def.on_duration = (0, 0);
    short_def.physics = None;
    let mut long_def = coef();
    long_def.tag = long_tag;
    long_def.flags = 0;
    long_def.physics = None;
    l.add_definition(short_def, sequence());
    l.add_definition(long_def, sequence());

    l.start_for_event(&CombatEvent::MonsterLocalGroup {
        tick: 1,
        monster: 42,
        object: 1,
        identifier: 100,
        local_group: short_tag,
    });
    let first_slot = *l.monster_groups.get(&42).unwrap();
    let object = |_: ObjectRef| Some([0x1000, 0x1000, 0]);
    let ground = |_: i32, _: i32| 0;
    let w = world(&object, &ground);
    for _ in 0..4 {
        l.update(1, &w);
    }
    assert!(l.groups[first_slot].is_none());
    assert!(!l.monster_groups.contains_key(&42));

    let reused = l
        .new_group(&NewGroup {
            definition: long_tag,
            point: [0x2000, 0x2000, 0],
            central: None,
            target: None,
            opacity: 0xffff,
            facing: 0,
        })
        .unwrap();
    assert_eq!(reused, first_slot);

    l.start_for_event(&CombatEvent::MonsterLocalGroupOff {
        tick: 5,
        monster: 42,
    });
    assert_ne!(l.groups[reused].unwrap().state, GroupState::Ending);

    let amb = l
        .start_ambient_group(
            AmbientSource {
                group: short_tag,
                tries: 1,
                period: 1,
            },
            [0x4000, 0x4000],
        )
        .unwrap();
    l.media_effect = Some((amb, 0xffff));
    for _ in 0..4 {
        l.update(1, &w);
    }
    assert!(l.media_effect.is_none());
}

#[test]
fn extreme_lpgr_and_physics_values_wrap_without_panic() {
    let mut r = LocalRandom::new(123);
    let orbit = OrbitPhysics {
        spin: 0,
        spin_range: 0,
        spin_acceleration: 0,
        radial_speed: 0,
        rise: 0,
        bob_rate: 1,
        bob_height: i16::MAX,
    };
    let _ = start_orbit(&mut r, (i32::MAX, 0), &orbit, Some(0));

    let mut p = Projectile {
        group: 0,
        velocity: [i32::MIN, i32::MIN, 0],
        period: 0,
        clock: 0,
        rising: 0,
        relative: [100, 100, 0],
        world: None,
        facing: 0,
        scale: 0,
        frame: 0,
        tick: 0,
        ticks_per_frame: 1,
        permutation: 0,
        age: 0,
        lifetime: 0,
        serial: 0,
    };
    let pull = PullPhysics {
        pull: i32::MIN,
        speed_limit: i32::MAX,
        height: 0,
        on_ground: false,
    };
    move_pull(&mut p, &pull, 1, [0; 3], &|_, _| 0);
}

#[test]
fn monster_ambient_lpgr_orbits_and_stays_separate_from_confusion() {
    let mut l = LocalProjectiles::new(9);
    let orb_tag = FourCC::new(*b"m&ff");
    let mut orb = coef();
    orb.tag = orb_tag;
    orb.flags = FLAG_START_COUNT;
    orb.count = (3, 0);
    orb.outward = (0x200, 0);
    orb.end_period = (0, 0);
    orb.physics = Some(LocalPhysics::Orbit(OrbitPhysics {
        spin_acceleration: 0,
        spin: 0x400,
        spin_range: 0,
        bob_height: 0x40,
        bob_rate: 0x1000,
        radial_speed: 0,
        rise: 0,
    }));
    l.add_definition(orb, sequence());
    l.add_definition(coef(), sequence());

    let obj_ref = ObjectRef {
        index: 7,
        identifier: 77,
    };
    l.start_for_event(&CombatEvent::MonsterAmbientLocalGroup {
        tick: 0,
        monster: 5,
        local_group: orb_tag,
        object: obj_ref.index,
        identifier: obj_ref.identifier,
        point: [0x1000, 0x1000, 0],
        facing: 0,
        collection: FourCC::new(*b"m&fe"),
        permutation: 0,
    });
    l.start_for_event(&CombatEvent::MonsterLocalGroup {
        tick: 0,
        monster: 5,
        local_group: FourCC::new(*b"coef"),
        object: obj_ref.index,
        identifier: obj_ref.identifier,
    });

    let amb_slot = *l.monster_ambient_groups.get(&5).unwrap();
    let conf_slot = *l.monster_groups.get(&5).unwrap();
    assert_ne!(amb_slot, conf_slot);

    let pos = std::cell::Cell::new([0x1000, 0x1000, 0]);
    let object = |o: ObjectRef| (o == obj_ref).then(|| pos.get());
    let ground = |_: i32, _: i32| 0;
    let w = world(&object, &ground);
    l.update(1, &w);
    assert_eq!(l.groups[amb_slot].unwrap().count, 3);

    pos.set([0x3000, 0x2000, 0x100]);
    l.update(1, &w);
    assert_eq!(l.groups[amb_slot].unwrap().center[0], 0x3000);
    assert_eq!(l.groups[amb_slot].unwrap().center[1], 0x2000);

    l.start_for_event(&CombatEvent::MonsterLocalGroupOff {
        tick: 2,
        monster: 5,
    });
    assert!(!l.monster_groups.contains_key(&5));
    assert_eq!(l.monster_ambient_groups.get(&5), Some(&amb_slot));
    assert_ne!(l.groups[amb_slot].unwrap().state, GroupState::Ending);

    l.start_for_event(&CombatEvent::MonsterAmbientLocalGroupOff {
        tick: 3,
        monster: 5,
    });
    assert!(!l.monster_ambient_groups.contains_key(&5));
    for _ in 0..4 {
        l.update(1, &w);
    }
    assert!(l.groups[amb_slot].is_none());
}

#[test]
fn monster_ambient_lpgr_inherits_color_table_when_collection_matches() {
    let mut l = LocalProjectiles::new(3);
    let tag_id = FourCC::new(*b"m&ff");
    let core_id = FourCC::new(*b"m&fe");
    let coll_id = FourCC::new(*b"fire");
    l.collections.insert(core_id, coll_id);

    let mut def = coef();
    def.tag = tag_id;
    def.collection_reference = core_id;
    def.flags = FLAG_START_COUNT | FLAG_INHERIT_COLOR_TABLE;
    def.count = (6, 0);
    def.physics = None;
    let mut seq = sequence();
    seq.permutations = 8;
    l.add_definition(def, seq);

    l.start_for_event(&CombatEvent::MonsterAmbientLocalGroup {
        tick: 0,
        monster: 1,
        local_group: tag_id,
        object: 10,
        identifier: 101,
        point: [0x1000, 0x1000, 0],
        facing: 0,
        collection: coll_id,
        permutation: 5,
    });
    let matched_slot = *l.monster_ambient_groups.get(&1).unwrap();
    let matched_perms: Vec<i16> = l
        .projectiles
        .iter()
        .flatten()
        .filter(|p| p.group == matched_slot)
        .map(|p| p.permutation)
        .collect();
    assert_eq!(matched_perms, vec![5; 6]);

    l.start_for_event(&CombatEvent::MonsterAmbientLocalGroup {
        tick: 0,
        monster: 2,
        local_group: tag_id,
        object: 11,
        identifier: 102,
        point: [0x2000, 0x2000, 0],
        facing: 0,
        collection: FourCC::new(*b"othr"),
        permutation: 5,
    });
    let other_slot = *l.monster_ambient_groups.get(&2).unwrap();
    let other_perms: Vec<i16> = l
        .projectiles
        .iter()
        .flatten()
        .filter(|p| p.group == other_slot)
        .map(|p| p.permutation)
        .collect();
    assert_eq!(other_perms.len(), 6);
    assert!(other_perms.iter().any(|&p| p != 5));
}

#[test]
fn for_map_preloads_monster_local_groups_and_startup_is_idempotent() {
    let lpgr_id = FourCC::new(*b"m&ff");
    let core_id = FourCC::new(*b"m&fe");
    let coll_id = FourCC::new(*b"fire");

    let mut catalog = ProjectileCatalog::default();
    catalog.monster_local_groups.push(lpgr_id);

    let mut lpgr_raw = vec![0u8; 0x80];
    lpgr_raw[0..4].copy_from_slice(&FLAG_START_COUNT.to_be_bytes());
    lpgr_raw[4..8].copy_from_slice(&core_id.0);
    lpgr_raw[8..12].copy_from_slice(&[0xff; 4]);
    lpgr_raw[0x18..0x1a].copy_from_slice(&2i16.to_be_bytes());

    let mut core_raw = vec![0u8; 16];
    core_raw[0..4].copy_from_slice(&coll_id.0);
    core_raw[4..6].copy_from_slice(&1i16.to_be_bytes());

    let mut coll_raw = vec![0u8; 512];
    coll_raw[0x80..0x84].copy_from_slice(&1i32.to_be_bytes());
    coll_raw[0x84..0x88].copy_from_slice(&0i32.to_be_bytes());
    coll_raw[320 + 64..320 + 68].copy_from_slice(&128i32.to_be_bytes());
    let seq_at = 320 + 128;
    coll_raw[seq_at + 0x08..seq_at + 0x0a].copy_from_slice(&1i16.to_be_bytes());
    coll_raw[seq_at + 0x0a..seq_at + 0x0c].copy_from_slice(&1i16.to_be_bytes());
    coll_raw[seq_at + 0x0c..seq_at + 0x0e].copy_from_slice(&1i16.to_be_bytes());

    let tag = |group: &[u8; 4], id: FourCC| -> Option<Vec<u8>> {
        match (group, id) {
            (b"lpgr", x) if x == lpgr_id => Some(lpgr_raw.clone()),
            (b"core", x) if x == core_id => Some(core_raw.clone()),
            (b".256", x) if x == coll_id => Some(coll_raw.clone()),
            _ => None,
        }
    };

    let (mut local, sources) = LocalProjectiles::for_map(&catalog, &[], &tag, 0);
    assert!(local.has_definition(lpgr_id));
    assert!(
        sources
            .iter()
            .any(|s| s.reference == core_id && s.collection == coll_id)
    );

    let mut world_sim = mandrake_sim::engine_rng::EngineWorld::default();
    let mut obj = mandrake_sim::engine_rng::EngineObject::new(3, coll_id);
    obj.identifier = 55;
    world_sim
        .monsters
        .push(mandrake_sim::engine_rng::EngineMonster {
            index: 0,
            identifier: 1000,
            first_draw: 0,
            definition: 0,
            object: obj,
            mode: 1,
            anim_state: 0x1a,
            speed: 0,
            position: (0x1000, 0x2000),
            flags: 0x8000,
            flags_8: 0,
            neighbours: 0,
            impassable: 0,
            ambient: None,
            unmodelled: None,
            mirrored: false,
            team: 0,
            owner: 0,
            facing: 0,
            formation: Default::default(),
            cell_link: 0,
            flying_height: 0,
        });
    world_sim.ambient_local_groups.insert(0, lpgr_id);

    local.start_monster_ambient_groups(&world_sim);
    let first_counts = local.counts();
    assert_eq!(first_counts, (2, 1));

    local.start_for_event(&CombatEvent::MonsterAmbientLocalGroup {
        tick: 0,
        monster: 0,
        local_group: lpgr_id,
        object: 3,
        identifier: 55,
        point: [0x1000, 0x2000, 0],
        facing: 0,
        collection: coll_id,
        permutation: 0,
    });
    assert_eq!(local.counts(), first_counts);
}
