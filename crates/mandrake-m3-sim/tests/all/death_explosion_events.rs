use mandrake_common::FourCC;
use mandrake_m3_sim::data::DAMAGE_TYPE_EXPLOSION;
use mandrake_m3_sim::{
    DEATH_NORMAL, M3DeathVisualEvent, M3ExplosionVisualEvent, M3ProjectileVisualEvents,
};

#[test]
fn visual_events_push_and_drain_round_trip() {
    let mut events = M3ProjectileVisualEvents::default();
    let death = M3DeathVisualEvent {
        tick: 42,
        object_index: 7,
        object_generation: 3,
        monster_index: 2,
        monster_tag: FourCC(*b"wari"),
        skelmodel_id: 99,
        death_kind: DEATH_NORMAL,
        is_gibbed: false,
        impact_origin: [100, 200, 300],
        impact_speed: 64,
        from_behind: true,
    };
    let explosion = M3ExplosionVisualEvent {
        tick: 43,
        origin: [500, 600, 700],
        max_radius: 1024,
        strength: 250,
        velocity_scale: 0x800,
        damage_type: DAMAGE_TYPE_EXPLOSION,
    };

    events.push_death_event(death);
    events.push_explosion_event(explosion);

    assert_eq!(events.drain_death_events(), vec![death]);
    assert!(events.drain_death_events().is_empty());
    assert_eq!(events.drain_explosion_events(), vec![explosion]);
    assert!(events.drain_explosion_events().is_empty());
}
