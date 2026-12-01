use mandrake_m3_sim::M3Rng;
use mandrake_m3_sim::combat::{hit_ratio, roll_damage};
use mandrake_m3_sim::data::DamageDef;

#[test]
fn unit_roll_damage_and_hit_ratio() {
    let mut rng = M3Rng::new(0x1234_5678);
    let fixed = DamageDef {
        damage_type: 5,
        flags: 0,
        damage_min: 40,
        damage_delta: 0,
        ..Default::default()
    };
    assert_eq!(roll_damage(&fixed, &mut rng), 40);

    let ranged = DamageDef {
        damage_type: 5,
        flags: 0,
        damage_min: 20,
        damage_delta: 30,
        ..Default::default()
    };
    for _ in 0..32 {
        let dmg = roll_damage(&ranged, &mut rng);
        assert!((20..50).contains(&dmg), "rolled {dmg} outside [20, 50)");
    }

    assert_eq!(hit_ratio(0, 100), 0);
    assert_eq!(hit_ratio(50, 100), 0x8000);
    assert_eq!(hit_ratio(150, 100), 0xffff);
    assert_eq!(hit_ratio(10, 0), 0);
}
